//! Durable local CLI sessions on `host.sock` (`TASK-462`).
//!
//! Backed by the host's existing digest-only [`BrowserSessions`] store using a dedicated synthetic
//! origin (`http://cli.host.sock:1`) and domain-separated SHA-256 digests so local CLI tokens can
//! never cross over with browser cookies, while automatically inheriting 30-day idle expiry,
//! password-change invalidation, account revocation, and host-wide session bounds.

use org_host_control::{
    ops::{AccountVerifyResult, CliSessionCreateResult},
    SessionHandle,
};
use org_proto::ApiError;
use sha2::{Digest as _, Sha256};

use super::{denied, digest, random_handle, unavailable, Authentication};
use crate::accounts::identity::AccountId;
use crate::control_listener::Connection;
use crate::sessions::{
    Admission, BrowserSessions, Ended, NewSession, Origin, Scheme, SessionDigest, IDLE_MS,
};

const CLI_COOKIE_DOMAIN: &[u8] = b"agentic-org/cli-local-session-cookie/v1";
const CLI_PROOF_DOMAIN: &[u8] = b"agentic-org/cli-local-session-proof/v1";

fn cli_origin() -> Origin {
    Origin::new(Scheme::Http, "cli.host.sock", 1).expect("valid static cli origin")
}

fn token_digests(token: &SessionHandle) -> (SessionDigest, SessionDigest) {
    let raw = token.expose().as_bytes();
    let hash = |domain: &[u8]| {
        let mut h = Sha256::new();
        h.update(domain);
        h.update(raw);
        SessionDigest(h.finalize().into())
    };
    (hash(CLI_COOKIE_DOMAIN), hash(CLI_PROOF_DOMAIN))
}

fn store_error<E>(_: E) -> ApiError {
    unavailable()
}

impl Authentication {
    /// Mints a durable local CLI token bound to the authenticated account of a live,
    /// non-authless `host.sock` session.
    pub(crate) fn create_cli_session(
        &self,
        connection: &Connection,
        handle: &SessionHandle,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<CliSessionCreateResult, ApiError> {
        let account = self.authorize(connection, handle)?;
        {
            let sessions = self.sessions.lock().map_err(|_| unavailable())?;
            let live = sessions.get(&digest(handle)).ok_or_else(denied)?;
            if live.local_authless {
                return Err(denied());
            }
        }
        let token = random_handle()?;
        let (cookie, proof) = token_digests(&token);
        let new = NewSession::new(account.account_id(), cookie, proof, cli_origin())
            .map_err(store_error)?;
        let sessions: &dyn BrowserSessions = &*self.db;
        match sessions.create(&new, now_ms).map_err(store_error)? {
            Admission::Created { reaped } => ended.extend(reaped),
            Admission::Full { reaped } => {
                ended.extend(reaped);
                return Err(unavailable());
            }
        }
        let idle_expires_at_ms = u64::try_from(now_ms.saturating_add(IDLE_MS)).unwrap_or(0);
        Ok(CliSessionCreateResult {
            token,
            account: account.account_id().into(),
            idle_expires_at_ms,
        })
    }

    /// Validates a saved local CLI token, refreshes its idle expiry, and issues a fresh
    /// connection-bound native session on `connection`.
    pub(crate) fn resume_cli_session(
        &self,
        connection: &Connection,
        token: &SessionHandle,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<AccountVerifyResult, ApiError> {
        let (cookie, proof) = token_digests(token);
        let origin = cli_origin();
        let sessions: &dyn BrowserSessions = &*self.db;
        let record = sessions
            .find(&cookie, &proof, &origin, now_ms)
            .map_err(store_error)?
            .ok_or_else(denied)?;
        let account_id = AccountId::parse(&record.account_id).map_err(|_| unavailable())?;
        let active = self
            .db
            .account_authority(&account_id)
            .map_err(store_error)?
            .filter(|a| a.revoked_at_ms().is_none());
        if active.is_none() {
            let removed = sessions
                .end_account(account_id.as_str(), None)
                .map_err(store_error)?;
            let ids: Vec<&str> = removed.iter().map(|e| e.id.as_str()).collect();
            self.touch_batcher.forget(&ids);
            ended.extend(removed);
            return Err(denied());
        }
        if now_ms.saturating_sub(record.last_activity_ms)
            >= IDLE_MS.saturating_sub(super::touch_batch::NEAR_EXPIRY_WINDOW_MS)
        {
            sessions
                .touch(&[(record.id.as_str(), now_ms)], now_ms)
                .map_err(store_error)?;
            self.touch_batcher.forget(&[record.id.as_str()]);
        } else {
            self.touch_batcher.record(&*self.db, &record.id, now_ms);
        }
        self.issue_for_account(connection, &account_id)
    }

    /// Revokes a saved local CLI token if it is present.
    pub(crate) fn revoke_cli_session(
        &self,
        token: &SessionHandle,
        now_ms: i64,
        ended: &mut Vec<Ended>,
    ) -> Result<(), ApiError> {
        let (cookie, proof) = token_digests(token);
        let origin = cli_origin();
        let sessions: &dyn BrowserSessions = &*self.db;
        if let Some(record) = sessions
            .find(&cookie, &proof, &origin, now_ms)
            .map_err(store_error)?
        {
            ended.extend(self.end_browser(&record.id)?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use org_host_control::{
        ops::{
            CliSessionCreate, CliSessionCreateParams, CliSessionResume, CliSessionResumeParams,
            CliSessionRevoke, CliSessionRevokeParams,
        },
        Hello, Password, SessionHandle,
    };
    use org_proto::{ErrorCode, Outcome};

    use super::*;
    use crate::authentication::tests::fixture;
    use crate::authentication::wall_ms;
    use crate::control_listener::Connection;
    use crate::sessions::BrowserSessions;

    #[test]
    fn create_resume_across_connections_and_revoke_durable_cli_session() {
        let (_root, auth, conn1) = fixture();
        let now_ms = wall_ms().unwrap() as i64;
        let signed = auth
            .verify(
                &conn1,
                "OWNER",
                &Password::new("synthetic test password".into()).unwrap(),
            )
            .unwrap();

        let mut ended = Vec::new();
        let durable = auth
            .create_cli_session(&conn1, &signed.session, now_ms, &mut ended)
            .expect("mint durable CLI token");
        assert_eq!(durable.account, signed.account);
        assert!(durable.idle_expires_at_ms > now_ms as u64);

        // Ending the original connection revokes its ephemeral handle, but the durable CLI token
        // still resumes on a brand-new host.sock connection.
        auth.disconnect(&conn1);
        assert_eq!(
            auth.authorize(&conn1, &signed.session).unwrap_err().code,
            ErrorCode::NotAuthorized
        );

        let conn2 = Connection::for_test();
        let resumed = auth
            .resume_cli_session(&conn2, &durable.token, now_ms + 1_000, &mut ended)
            .expect("resume on new connection");
        assert_eq!(resumed.account, signed.account);
        auth.authorize(&conn2, &resumed.session)
            .expect("resumed session is live on conn2");

        // Revoking the durable token invalidates future resumes.
        auth.revoke_cli_session(&durable.token, now_ms + 2_000, &mut ended)
            .expect("revoke durable CLI token");
        let conn3 = Connection::for_test();
        let err = auth
            .resume_cli_session(&conn3, &durable.token, now_ms + 3_000, &mut ended)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotAuthorized);
    }

    #[test]
    fn create_cli_session_refuses_local_authless_session() {
        let (_root, auth, conn) = fixture();
        let now_ms = wall_ms().unwrap() as i64;
        let local = auth
            .local_sign_in(&conn, true)
            .expect("local authless sign-in");
        let mut ended = Vec::new();
        let err = auth
            .create_cli_session(&conn, &local.session, now_ms, &mut ended)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotAuthorized);
    }

    #[test]
    fn cli_session_is_isolated_from_browser_origins_and_invalidated_on_account_session_end() {
        let (_root, auth, conn) = fixture();
        let now_ms = wall_ms().unwrap() as i64;
        let signed = auth
            .verify(
                &conn,
                "OWNER",
                &Password::new("synthetic test password".into()).unwrap(),
            )
            .unwrap();
        let mut ended = Vec::new();
        let durable = auth
            .create_cli_session(&conn, &signed.session, now_ms, &mut ended)
            .expect("mint durable CLI token");

        // The token digests cannot authenticate a browser session on a real HTTP origin.
        let (cookie, proof) = token_digests(&durable.token);
        let browser_origin = Origin::new(Scheme::Http, "127.0.0.1", 48123).unwrap();
        let sessions: &dyn BrowserSessions = &*auth.db;
        assert!(
            sessions
                .find(&cookie, &proof, &browser_origin, now_ms)
                .unwrap()
                .is_none(),
            "CLI token must never authenticate a browser origin"
        );

        // Ending all sessions for the account (as password reset/change does) invalidates it.
        sessions.end_account(&signed.account, None).unwrap();
        let conn2 = Connection::for_test();
        let err = auth
            .resume_cli_session(&conn2, &durable.token, now_ms + 500, &mut ended)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotAuthorized);
    }

    #[test]
    fn web_connection_refuses_cli_session_operations() {
        let home = tempfile::tempdir().unwrap();
        let (_root, auth, _conn) = fixture();
        let svc = crate::service::tests::service(home.path()).with_authentication(Some(Arc::new(auth)));
        let (web, mut peer, offices) = crate::service::tests::web_peer_for(
            svc,
            r#"{"address":"127.0.0.1","port":48123,"scheme":"http_loopback","origin":"http://127.0.0.1:48123","hsts":"off"}"#,
        );
        crate::service::tests::exchange::<Hello>(&mut peer, 1, &Default::default())
            .unwrap()
            .into_result::<Hello>()
            .unwrap();
        let handle = SessionHandle::new("a".repeat(32)).unwrap();
        let create = crate::service::tests::exchange::<CliSessionCreate>(
            &mut peer,
            2,
            &CliSessionCreateParams {
                session: SessionHandle::new(handle.expose().to_owned()).unwrap(),
            },
        );
        assert!(matches!(
            create.map(|r| r.outcome),
            Some(Outcome::Error(e)) if e.code == ErrorCode::NotAuthorized
        ));
        let resume = crate::service::tests::exchange::<CliSessionResume>(
            &mut peer,
            3,
            &CliSessionResumeParams {
                token: SessionHandle::new(handle.expose().to_owned()).unwrap(),
            },
        );
        assert!(matches!(
            resume.map(|r| r.outcome),
            Some(Outcome::Error(e)) if e.code == ErrorCode::NotAuthorized
        ));
        let revoke = crate::service::tests::exchange::<CliSessionRevoke>(
            &mut peer,
            4,
            &CliSessionRevokeParams { token: handle },
        );
        assert!(matches!(
            revoke.map(|r| r.outcome),
            Some(Outcome::Error(e)) if e.code == ErrorCode::NotAuthorized
        ));
        drop(web);
        offices.shutdown();
    }
}
