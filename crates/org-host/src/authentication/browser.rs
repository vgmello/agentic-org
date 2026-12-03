//! Browser sessions on the web process's control connection (A3 plan B4; ADR-0013).
//!
//! Unlike native sessions these are stored records ([`BrowserSessions`]) that
//! outlive the control connection: no absolute lifetime, no per-connection or
//! per-account cap, only the 30-day idle rule and the host-wide bound. Only
//! digests of the browser's cookie and proof reach the host. Every ended session
//! is appended to the caller's `ended` list, also on a refusal, and the caller pushes `session.ended` after the delete on the
//! same ordered connection writer.
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use argon2::password_hash::{PasswordHash, PasswordVerifier};
use org_host_control::browser::{
    BrowserAccount, BrowserAuthEnableParams, BrowserOpenChannelParams, BrowserOrigin,
    BrowserSession, BrowserSessionGrantParams, BrowserWebhookGrantParams, Digest32,
    LinkRegisterParams, SessionSignInParams, SessionValidateParams,
};
use org_host_control::listen::ListenConfig;
use org_host_control::ops::LinkedOrg;
use org_host_control::organization::BrowserAuth;
use org_proto::{ApiError, ErrorCode};

use super::grants::{sign_grant, GrantInput};
use super::{
    argon, denied, hash_password, unavailable, Authentication, HashPermit, WebChannel, MAX_HASHES,
};
use crate::accounts::identity::{AccountId, LoginKey};
use crate::accounts::rules::{check_new_password, PasswordRule, Username};
use crate::accounts::store::{AccountStore, Attempt, ClientAddress, NewAccount, ThrottleKey};
use crate::control_listener::{ChannelReceipt, Connection};
use crate::links::LinkKind;
use crate::sessions::{
    Admission, BrowserSessions, Ended, NewSession, Origin, Scheme, SessionDigest, IDLE_MS,
};

/// Wire bound on the login and password fields, checked before any
/// normalization or Argon2 work.
pub(crate) const FIELD_MAX_BYTES: usize = 4096;

pub(super) fn not_found() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "link not found")
}
pub(super) fn origin(origin: &BrowserOrigin) -> Result<Origin, ApiError> {
    Scheme::parse(&origin.scheme)
        .and_then(|scheme| Origin::new(scheme, &origin.host, origin.port).ok())
        .ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, "invalid origin"))
}
pub(super) fn digest(value: &Digest32) -> SessionDigest {
    SessionDigest(value.0)
}
pub(super) fn store_error<E>(_: E) -> ApiError {
    unavailable()
}
/// `rate_limited` with the longest wait if any of `keys` is locked.
pub(super) fn unless_locked(
    accounts: &dyn AccountStore,
    keys: &[ThrottleKey<'_>],
    now_ms: i64,
) -> Result<(), ApiError> {
    let mut retry = 0;
    for key in keys {
        let state = accounts.throttle(key, now_ms).map_err(store_error)?;
        if state.locked {
            retry = retry.max(state.retry_after_ms);
        }
    }
    if retry > 0 {
        return Err(ApiError::rate_limited(u64::try_from(retry).unwrap_or(1)));
    }
    Ok(())
}
/// Records one failure on each of `keys`.
pub(super) fn failed(
    accounts: &dyn AccountStore,
    keys: &[ThrottleKey<'_>],
    now_ms: i64,
) -> Result<(), ApiError> {
    for key in keys {
        accounts
            .record(key, Attempt::Failure, now_ms)
            .map_err(store_error)?;
    }
    Ok(())
}

fn validate_registration_inputs(
    params: &LinkRegisterParams,
) -> Result<(Username, Origin), ApiError> {
    if params.login.len() > FIELD_MAX_BYTES {
        return Err(ApiError::rule("login", "format"));
    }
    let username = Username::new(&params.login).map_err(|_| ApiError::rule("login", "format"))?;
    check_new_password(params.password.expose()).map_err(|rule| match rule {
        PasswordRule::TooShort => ApiError::rule("password", "too_short"),
        PasswordRule::TooLong => ApiError::rule("password", "too_long"),
    })?;
    let origin = origin(&params.origin)?;
    Ok((username, origin))
}

/// Maximum concurrent live webhook Web channels permitted per organization on the host.
///
/// Leaves at least `MAX_WEB_CHANNELS - MAX_WEBHOOK_CHANNELS_PER_ORG` slots free for human
/// browser sessions even during unauthenticated webhook bursts or reconnect overlap.
const MAX_WEBHOOK_CHANNELS_PER_ORG: usize = 2;

/// Opened Web channel descriptor returned to the service layer for transfer delivery.
pub(crate) type OpenedWebChannel = (
    String,
    std::os::unix::net::UnixStream,
    crate::supervisor::channels::ChannelSlot,
);

impl Authentication {
    pub(super) fn permit(&self) -> Result<HashPermit<'_>, ApiError> {
        self.hashing
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_HASHES).then_some(n + 1)
            })
            .map_err(|_| unavailable())?;
        Ok(HashPermit(&self.hashing))
    }

    /// `link.register`: redeems either the initial/reset administrator registration link OR an
    /// organization person invitation link (`invite:<org_id>:<member_id>`) and signs the new
    /// account in. The per-address throttle is read first, and a link that would not redeem is
    /// refused before any Argon2 work; every link refusal counts on the address.
    pub(crate) fn register(
        &self,
        params: &LinkRegisterParams,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<BrowserSession, ApiError> {
        let accounts: &dyn AccountStore = &*self.db;
        let address = ClientAddress::of(params.client_address);
        let keys = [ThrottleKey::Address(&address)];
        unless_locked(accounts, &keys, now_ms)?;
        let refuse = || failed(accounts, &keys, now_ms).and(Err(not_found()));
        let Some(token) = crate::links::Token::parse(params.link.expose()) else {
            return refuse();
        };
        let (username, origin) = validate_registration_inputs(params)?;
        let Ok(subject) = self
            .db
            .peek_link_subject(LinkKind::Registration, &token, now_ms)
            .map_err(store_error)?
        else {
            return refuse();
        };
        let verifier = {
            let _permit = self.permit()?;
            hash_password(&params.password)?
        };
        let new = NewAccount::new(username, verifier).map_err(store_error)?;
        if crate::hostdb::multi_person::parse_invite_subject(&subject).is_some() {
            return self.complete_invite_registration(&token, &new, params, origin, now_ms, ended);
        }
        self.complete_admin_registration(&token, &new, params, origin, now_ms, ended)
    }

    /// `session.sign_in`: one identical refusal for an unknown login, a wrong
    /// password and a revoked account; `rate_limited` before taking a hash
    /// permit or doing any Argon2 work.
    pub(crate) fn sign_in_browser(
        &self,
        params: &SessionSignInParams,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<BrowserSession, ApiError> {
        if params.login.len() > FIELD_MAX_BYTES || params.password.expose().len() > FIELD_MAX_BYTES
        {
            return Err(denied());
        }
        let origin = origin(&params.origin)?;
        // An unformattable login is an unknown login (SIGN-4 sameness).
        let key = LoginKey::new(&params.login).ok();
        let address = ClientAddress::of(params.client_address);
        let mut keys = vec![ThrottleKey::Address(&address)];
        if let Some(key) = &key {
            keys.push(ThrottleKey::Login(key));
        }
        let accounts: &dyn AccountStore = &*self.db;
        unless_locked(accounts, &keys, now_ms)?;
        let _permit = self.permit()?;
        let credentials = match &key {
            Some(key) => accounts.credentials(key).map_err(store_error)?,
            None => None,
        }
        .filter(|c| c.verifier.expose() != crate::hostdb::LOCAL_AUTHLESS_VERIFIER);
        let verifier = credentials.as_ref().map_or(&self.dummy, |c| &c.verifier);
        let parsed = PasswordHash::new(verifier.expose()).map_err(|_| unavailable())?;
        let matches = argon()?
            .verify_password(params.password.expose().as_bytes(), &parsed)
            .is_ok();
        let account = credentials
            .filter(|c| matches && !c.revoked)
            .map(|c| c.account_id);
        let Some(account) = account else {
            // Every failure counts on the address and, when well formed, the login.
            failed(accounts, &keys, now_ms)?;
            return Err(denied());
        };
        if let Some(key) = &key {
            // Success clears the login's budget only; the address keeps its count.
            accounts
                .record(&ThrottleKey::Login(key), Attempt::Success, now_ms)
                .map_err(store_error)?;
        }
        self.start(
            &account,
            digest(&params.cookie_digest),
            digest(&params.proof_digest),
            origin,
            now_ms,
            ended,
        )
    }

    /// `session.validate`: the live session, touched. A session whose account is
    /// gone or revoked ends with every other session of that account.
    pub(crate) fn validate_browser(
        &self,
        params: &SessionValidateParams,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<BrowserSession, ApiError> {
        let origin = origin(&params.origin)?;
        let sessions: &dyn BrowserSessions = &*self.db;
        let record = sessions
            .find(
                &digest(&params.cookie_digest),
                &digest(&params.proof_digest),
                &origin,
                now_ms,
            )
            .map_err(store_error)?
            .ok_or_else(denied)?;
        let account = AccountId::parse(&record.account_id).map_err(|_| unavailable())?;
        match self.view(&record.id, &account, now_ms)? {
            Some(view) => {
                // Flush synchronously when close to the 30-day idle boundary so a follow-up
                // request or reap cannot observe stale `last_activity_ms` and falsely expire.
                if now_ms.saturating_sub(record.last_activity_ms)
                    >= IDLE_MS.saturating_sub(super::touch_batch::NEAR_EXPIRY_WINDOW_MS)
                {
                    let sessions: &dyn BrowserSessions = &*self.db;
                    sessions
                        .touch(&[(record.id.as_str(), now_ms)], now_ms)
                        .map_err(store_error)?;
                    self.touch_batcher.forget(&[record.id.as_str()]);
                } else {
                    self.touch_batcher.record(&*self.db, &record.id, now_ms);
                }
                Ok(view)
            }
            None => {
                let removed = sessions
                    .end_account(account.as_str(), None)
                    .map_err(store_error)?;
                let ids: Vec<&str> = removed.iter().map(|e| e.id.as_str()).collect();
                self.touch_batcher.forget(&ids);
                ended.extend(removed);
                Err(denied())
            }
        }
    }

    /// The account a browser pair acts for, from current registry authority: the same
    /// check as `session.validate` (the session is touched; a session whose account is gone
    /// or revoked ends), returning the account record instead of its view.
    pub(crate) fn browser_account(
        &self,
        params: &SessionValidateParams,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<crate::hostdb::accounts::Account, ApiError> {
        let view = self.validate_browser(params, now_ms, ended)?;
        let id = AccountId::parse(&view.account.id).map_err(|_| unavailable())?;
        self.db
            .account_authority(&id)
            .map_err(|_| unavailable())?
            .filter(|a| a.revoked_at_ms().is_none())
            .ok_or_else(denied)
    }

    /// Whether authentication is currently enforced on this host (`false` on default local HTTP HQ).
    pub(crate) fn auth_enabled(&self) -> Result<bool, ApiError> {
        self.db.auth_enabled().map_err(|_| unavailable())
    }

    /// Synthetic session ID used for HMAC grants in local-authless mode (valid 26-char ULID).
    pub(super) const LOCAL_AUTHLESS_SESSION_ID: &'static str = "01000000000000000000000000";

    /// Verifies that `connection` is an admitted web connection whose listener allows local
    /// authless access (`ListenConfig::allows_local_authless`) and returns the active
    /// local-authless owner account ID, failing closed with `not_authorized` otherwise.
    fn local_authless_owner_id(&self, connection: &Connection) -> Result<AccountId, ApiError> {
        if !connection
            .web_listen()
            .is_some_and(ListenConfig::allows_local_authless)
        {
            return Err(denied());
        }
        self.db
            .local_authless_account()
            .map_err(|_| unavailable())?
            .ok_or_else(denied)
    }

    /// `browser.local_session`: returns the implicit local owner's session view while auth is
    /// disabled on a local plain-HTTP instance.
    pub(crate) fn local_authless_session(
        &self,
        connection: &Connection,
        now_ms: i64,
    ) -> Result<BrowserSession, ApiError> {
        let id = self.local_authless_owner_id(connection)?;
        self.view(Self::LOCAL_AUTHLESS_SESSION_ID, &id, now_ms)
            .map_err(store_error)?
            .ok_or_else(denied)
    }

    /// Authorizes a [`BrowserAuth`] envelope, allowing `local_authless` ONLY on a local plain-HTTP
    /// instance whose authentication is disabled; otherwise validates the session pair digests.
    pub(crate) fn browser_auth_account(
        &self,
        connection: &Connection,
        auth: &BrowserAuth,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<crate::hostdb::accounts::Account, ApiError> {
        if auth.local_authless {
            let id = self.local_authless_owner_id(connection)?;
            return self
                .db
                .account_authority(&id)
                .map_err(|_| unavailable())?
                .filter(|a| a.revoked_at_ms().is_none())
                .ok_or_else(denied);
        }
        self.browser_account(
            &SessionValidateParams {
                cookie_digest: auth.cookie_digest,
                proof_digest: auth.proof_digest,
                origin: auth.origin.clone(),
            },
            now_ms,
            ended,
        )
    }

    /// `browser.auth_enable`: opt-in authentication enablement on a local authless HTTP instance.
    /// Validates login/password rules, hashes password with Argon2id, upgrades the local owner
    /// account atomically (preserving all linked orgs), and starts a real browser session.
    pub(crate) fn enable_local_auth(
        &self,
        connection: &Connection,
        params: &BrowserAuthEnableParams,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<BrowserSession, ApiError> {
        if !connection
            .web_listen()
            .is_some_and(ListenConfig::allows_local_authless)
        {
            return Err(denied());
        }
        if self
            .db
            .local_authless_account()
            .map_err(|_| unavailable())?
            .is_none()
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "authentication is already enabled",
            ));
        }
        if params.login.len() > FIELD_MAX_BYTES {
            return Err(ApiError::rule("login", "format"));
        }
        let username =
            Username::new(&params.login).map_err(|_| ApiError::rule("login", "format"))?;
        check_new_password(params.password.expose()).map_err(|rule| match rule {
            PasswordRule::TooShort => ApiError::rule("password", "too_short"),
            PasswordRule::TooLong => ApiError::rule("password", "too_long"),
        })?;
        let origin = origin(&params.origin)?;
        let verifier = {
            let _permit = self.permit()?;
            hash_password(&params.password)?
        };
        let account_id = self
            .db
            .enable_local_auth(&username, &verifier, now_ms)
            .map_err(|err| match err {
                crate::hostdb::Error::Conflict => {
                    ApiError::new(ErrorCode::Conflict, "authentication is already enabled")
                }
                _ => unavailable(),
            })?;
        ended.push(Ended {
            id: Self::LOCAL_AUTHLESS_SESSION_ID.to_owned(),
            account_id: account_id.as_str().to_owned(),
        });
        self.start(
            &account_id,
            digest(&params.cookie_digest),
            digest(&params.proof_digest),
            origin,
            now_ms,
            ended,
        )
    }

    /// `session.end`: deletes one session. Ending an unknown session is not an error.
    pub(crate) fn end_browser(&self, session_id: &str) -> Result<Vec<Ended>, ApiError> {
        self.touch_batcher.forget(&[session_id]);
        let sessions: &dyn BrowserSessions = &*self.db;
        Ok(sessions
            .end(session_id)
            .map_err(store_error)?
            .into_iter()
            .collect())
    }

    /// `browser.open_channel`: opens a Web channel to an office linked to the browser
    /// session's account and binds the channel slot to the admitted web connection.
    pub(crate) fn open_browser_channel(
        &self,
        connection: &Connection,
        params: &BrowserOpenChannelParams,
        endpoint: Arc<crate::supervisor::channels::Endpoint>,
        organization: &str,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<OpenedWebChannel, ApiError> {
        let account = self.browser_auth_account(connection, &params.auth, now_ms, ended)?;
        if !account
            .links()
            .iter()
            .any(|link| link.org_id() == organization)
        {
            return Err(denied());
        }
        let (id, socket, slot) = endpoint
            .open(org_office_launch::ChannelKind::Web)
            .map_err(|_| unavailable())?;
        // Recheck session authority after worker handoff so a concurrent sign-out or auth enable
        // cannot install a channel.
        let account = self.browser_auth_account(connection, &params.auth, now_ms, ended)?;
        if !account
            .links()
            .iter()
            .any(|link| link.org_id() == organization)
        {
            return Err(denied());
        }
        let alive = connection.liveness();
        if alive
            .upgrade()
            .is_none_or(|closed| closed.load(Ordering::SeqCst))
            || !slot.is_live()
        {
            return Err(unavailable());
        }
        let mut channels = self.web_channels.lock().map_err(|_| unavailable())?;
        channels.retain(|_, channel| channel.live());
        if channels.len() >= 64 {
            return Err(unavailable());
        }
        channels.insert(
            id.clone(),
            WebChannel {
                endpoint: Arc::downgrade(&endpoint),
                organization: organization.into(),
                office: endpoint.office.clone(),
                connection: alive,
                webhook_only: false,
                _slot: slot.clone(),
            },
        );
        Ok((id, socket, slot))
    }

    /// `browser.grant`: mints a short-lived HMAC-signed office grant for the live browser
    /// session over an already-acknowledged Web channel on this connection.
    pub(crate) fn grant_browser(
        &self,
        connection: &Connection,
        params: &BrowserSessionGrantParams,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<org_host_control::ops::SessionGrantResult, ApiError> {
        if !connection.channel_received(&params.channel_id) {
            return Err(denied());
        }
        let session = if params.auth.local_authless {
            self.local_authless_session(connection, now_ms)?
        } else {
            let validate = SessionValidateParams {
                cookie_digest: params.auth.cookie_digest,
                proof_digest: params.auth.proof_digest,
                origin: params.auth.origin.clone(),
            };
            self.validate_browser(&validate, now_ms, ended)?
        };
        let account_id = AccountId::parse(&session.account.id).map_err(|_| unavailable())?;
        let account = self
            .db
            .account_authority(&account_id)
            .map_err(|_| unavailable())?
            .filter(|a| a.revoked_at_ms().is_none())
            .ok_or_else(denied)?;
        let (endpoint, organization) = {
            let channels = self.web_channels.lock().map_err(|_| unavailable())?;
            let bound = channels.get(&params.channel_id).ok_or_else(denied)?;
            if bound.webhook_only
                || !bound.connection.ptr_eq(&connection.liveness())
                || !bound._slot.is_live()
            {
                return Err(denied());
            }
            let endpoint = bound.endpoint.upgrade().ok_or_else(unavailable)?;
            if endpoint.office != params.office_id || !endpoint.is_live() {
                return Err(denied());
            }
            (endpoint, bound.organization.clone())
        };
        let link = account
            .links()
            .iter()
            .find(|link| link.org_id() == organization)
            .ok_or_else(denied)?;
        let now_u64 = u64::try_from(now_ms).map_err(|_| unavailable())?;
        let remaining_ms = session.idle_expires_at_ms.saturating_sub(now_u64);
        let ttl = Duration::from_millis(remaining_ms).min(Duration::from_secs(300));
        sign_grant(
            &endpoint,
            GrantInput {
                account: account.account_id(),
                member: link.member_id(),
                org_id: &organization,
                office_id: &params.office_id,
                channel_id: &params.channel_id,
                session_id: &session.session_id,
                ttl,
            },
        )
    }

    /// `browser.webhook_open_channel`: opens a Web channel to an organization's HQ office for
    /// forwarding HMAC-signed external webhooks from the admitted web process.
    ///
    /// Caps live webhook channels per organization (`MAX_WEBHOOK_CHANNELS_PER_ORG`) before
    /// acquiring an office `ChannelKind::Web` slot so webhook floods cannot exhaust
    /// `MAX_WEB_CHANNELS` or starve browser sessions.
    pub(crate) fn open_webhook_channel(
        &self,
        connection: &Connection,
        endpoint: Arc<crate::supervisor::channels::Endpoint>,
        organization: &str,
    ) -> Result<OpenedWebChannel, ApiError> {
        {
            let mut channels = self.web_channels.lock().map_err(|_| unavailable())?;
            channels.retain(|_, channel| channel.live());
            let org_webhooks = channels
                .values()
                .filter(|c| c.webhook_only && c.organization == organization)
                .count();
            if channels.len() >= 64 || org_webhooks >= MAX_WEBHOOK_CHANNELS_PER_ORG {
                return Err(unavailable());
            }
        }
        let (id, socket, slot) = endpoint
            .open(org_office_launch::ChannelKind::Web)
            .map_err(|_| unavailable())?;
        let alive = connection.liveness();
        if alive
            .upgrade()
            .is_none_or(|closed| closed.load(Ordering::SeqCst))
            || !slot.is_live()
        {
            return Err(unavailable());
        }
        let mut channels = self.web_channels.lock().map_err(|_| unavailable())?;
        channels.retain(|_, channel| channel.live());
        let org_webhooks = channels
            .values()
            .filter(|c| c.webhook_only && c.organization == organization)
            .count();
        if channels.len() >= 64 || org_webhooks >= MAX_WEBHOOK_CHANNELS_PER_ORG {
            return Err(unavailable());
        }
        channels.insert(
            id.clone(),
            WebChannel {
                endpoint: Arc::downgrade(&endpoint),
                organization: organization.into(),
                office: endpoint.office.clone(),
                connection: alive,
                webhook_only: true,
                _slot: slot.clone(),
            },
        );
        Ok((id, socket, slot))
    }

    /// `browser.webhook_grant`: mints a short-lived (60s) webhook-only grant whose principal
    /// (`__github_webhook__`) is admitted by the office strictly for `github.webhook.ingest`.
    pub(crate) fn grant_webhook(
        &self,
        connection: &Connection,
        params: &BrowserWebhookGrantParams,
    ) -> Result<org_host_control::ops::SessionGrantResult, ApiError> {
        const WEBHOOK_SESSION_ID: &str = "01000000000000000000000001";
        let receipt = connection.channel_receipt(&params.channel_id);
        let endpoint = {
            let channels = self.web_channels.lock().map_err(|_| unavailable())?;
            let bound = channels.get(&params.channel_id).ok_or_else(denied)?;
            if !bound.webhook_only
                || !bound.connection.ptr_eq(&connection.liveness())
                || bound.organization != params.org_id
                || bound.office != params.office_id
            {
                return Err(denied());
            }
            if matches!(receipt, ChannelReceipt::Closed) || !bound._slot.is_live() {
                return Err(unavailable());
            }
            let endpoint = bound.endpoint.upgrade().ok_or_else(unavailable)?;
            if endpoint.office != params.office_id {
                return Err(denied());
            }
            if !endpoint.is_live() {
                return Err(unavailable());
            }
            if receipt != ChannelReceipt::Live {
                return Err(denied());
            }
            endpoint
        };
        sign_grant(
            &endpoint,
            GrantInput {
                account: "github-webhook",
                member: org_proto::github::WEBHOOK_PRINCIPAL_MEMBER,
                org_id: &params.org_id,
                office_id: &params.office_id,
                channel_id: &params.channel_id,
                session_id: WEBHOOK_SESSION_ID,
                ttl: Duration::from_secs(60),
            },
        )
    }

    pub(super) fn start(
        &self,
        account: &AccountId,
        cookie: SessionDigest,
        proof: SessionDigest,
        origin: Origin,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<BrowserSession, ApiError> {
        // Flush pending touches before `create` reaps expired sessions so an active session
        // with a buffered touch cannot be reaped on stale `last_activity_ms`.
        self.touch_batcher.flush(&*self.db, now_ms, true);
        let new = NewSession::new(account.as_str(), cookie, proof, origin).map_err(store_error)?;
        let sessions: &dyn BrowserSessions = &*self.db;
        match sessions.create(&new, now_ms).map_err(store_error)? {
            Admission::Created { reaped } => {
                ended.extend(reaped);
                match self.view(&new.id, account, now_ms) {
                    Ok(Some(view)) => Ok(view),
                    // The account went away or failed to load after the insert:
                    // the new session must not outlive the refusal.
                    other => {
                        ended.extend(sessions.end(&new.id).map_err(store_error)?);
                        Err(other.err().unwrap_or_else(denied))
                    }
                }
            }
            // The same body for every account (SES-6).
            Admission::Full { reaped } => {
                ended.extend(reaped);
                Err(unavailable())
            }
        }
    }

    /// The session view from current registry authority; `None` if the account
    /// no longer exists or is revoked.
    fn view(
        &self,
        session_id: &str,
        account: &AccountId,
        now_ms: i64,
    ) -> Result<Option<BrowserSession>, ApiError> {
        let Some(account) = self
            .db
            .account_authority(account)
            .map_err(|_| unavailable())?
            .filter(|a| a.revoked_at_ms().is_none())
        else {
            return Ok(None);
        };
        let ms = |v: i64| u64::try_from(v).map_err(|_| unavailable());
        Ok(Some(BrowserSession {
            session_id: session_id.to_owned(),
            account: BrowserAccount {
                id: account.account_id().into(),
                login: account.login().into(),
                time_zone: account.time_zone().map(str::to_owned),
                last_org_id: account.last_org_id().map(str::to_owned),
            },
            admin: account.admin(),
            orgs: account
                .links()
                .iter()
                .map(|l| LinkedOrg {
                    org_id: l.org_id().into(),
                    name: String::new(),
                    employee_id: l.member_id().into(),
                    office_ids: vec![],
                })
                .collect(),
            server_time_ms: ms(now_ms)?,
            idle_expires_at_ms: ms(now_ms.saturating_add(IDLE_MS))?,
        }))
    }
}

#[cfg(test)]
mod tests;
