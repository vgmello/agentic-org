//! Connecting a CLI command to its instance: the local peer check, reusing a saved local
//! sign-in session (`cli.session.resume`), signing in with a password or browser approval (and
//! persisting the reusable local token via `cli.session.create`), and ending the per-command
//! session handle. Every failure is a [`HostCliError`]: a sign-in the person cannot make (not
//! signed in, expired/revoked saved session, wrong password, declined or expired approval, a
//! password this system may not send) is `Auth`, a cancelled password entry `Cancelled`.

use std::cell::RefCell;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use org_host_control::ops::{
    AccountVerify, AccountVerifyParams, CliApprovalCreate, CliApprovalCreateParams,
    CliApprovalPoll, CliApprovalPollParams, CliApprovalPollResult, CliSessionCreate,
    CliSessionCreateParams, CliSessionResume, CliSessionResumeParams, CliSessionRevoke,
    CliSessionRevokeParams, LinkedOrg, SessionEnd, SessionLocal, SessionLocalParams, SessionParams,
};
use org_host_control::{Password, SessionHandle};
use org_proto::ErrorCode;

use org_host::human::Wire;

use super::admin_reset::not_running;
use super::local_session::{self, LocalSession};
use super::wire::{connect_verified, registered};
use crate::cli_error::{refused_by, sign_in_refused, HostCliError};

/// Authentication and target-routing options for an operator CLI command (`TASK-462`).
#[derive(Debug, Clone, Default)]
pub struct CliAuth<'a> {
    /// Explicit `--login <user>` password sign-in on local `host.sock`.
    pub login: Option<&'a str>,
    /// Explicit `--server <origin>` remote gateway override.
    pub server: Option<&'a str>,
    /// Explicit `--tls-pin <fingerprint>` remote TLS certificate fingerprint override.
    pub tls_pin: Option<&'a str>,
    /// True when `--name` / `--instance` was passed explicitly on the command line.
    pub explicit_instance: bool,
    /// Whether interactive browser approval is allowed when no saved session is present.
    pub interactive: bool,
}

impl<'a> CliAuth<'a> {
    pub fn local(login: Option<&'a str>, interactive: bool) -> Self {
        Self {
            login,
            server: None,
            tls_pin: None,
            explicit_instance: false,
            interactive,
        }
    }
}

/// What office commands need from the person: their password, asked once after the host is verified.
pub(crate) type AskPassword<'a> = &'a mut dyn FnMut() -> Result<Password, String>;

/// The instance an office command acts on.
pub struct Target<'a> {
    pub socket: &'a Path,
    pub instance_id: &'a str,
    pub name: Option<&'a str>,
}

pub(super) const APPROVAL_POLL_INTERVAL: Duration = Duration::from_millis(250);

pub(super) const APPROVAL_MAX_WAIT: Duration = Duration::from_secs(10 * 60);

/// Connects to the instance's `host.sock` after checking who serves it. A host that fails
/// the check is refused in the check's own words; only a failure to reach the service says
/// that it is not running.
pub(super) fn connect_local_peer(target: &Target<'_>) -> Result<Wire, HostCliError> {
    let refused = RefCell::new(None);
    connect_verified(target.socket, target.instance_id, |stream: &UnixStream| {
        org_host::human::verify_host(stream)
            .map(|_| ())
            .inspect_err(|why| *refused.borrow_mut() = Some(why.clone()))
    })
    .map_err(|why| {
        HostCliError::runtime(
            refused
                .take()
                .unwrap_or_else(|| not_running(target.name, why)),
        )
    })
}

/// [`connect_local_peer`] for a command that sends a password: a host this system can
/// identify only by its user is sent none, and that refusal is `Auth` (sign in through the
/// browser instead).
pub(super) fn connect_for_secrets(
    socket: &Path,
    instance_id: &str,
    name: Option<&str>,
) -> Result<Wire, HostCliError> {
    let refused = RefCell::new(None);
    connect_verified(socket, instance_id, |stream: &UnixStream| {
        let host = org_host::human::verify_host(stream)
            .inspect_err(|why| *refused.borrow_mut() = Some(HostCliError::runtime(why.clone())))?;
        host.may_receive_secrets()
            .inspect_err(|why| *refused.borrow_mut() = Some(HostCliError::auth(why.clone())))
    })
    .map_err(|why| {
        refused
            .take()
            .unwrap_or_else(|| HostCliError::runtime(not_running(name, why)))
    })
}

pub(super) fn end_session(wire: &mut Wire, session: &SessionHandle) {
    let handle = SessionHandle::new(session.expose().into()).expect("a live handle");
    let _ = wire.call::<SessionEnd>(&SessionParams { session: handle }, None);
}

fn revoke_local_token_best_effort(wire: &mut Wire, raw_token: &str) {
    if let Ok(token) = SessionHandle::new(raw_token.to_owned()) {
        let _ = wire.call::<CliSessionRevoke>(&CliSessionRevokeParams { token }, None);
    }
}

/// Exchanges a live authenticated `host.sock` session for a durable local CLI token and stores it
/// in the private `0600` local session file. Revokes any replaced token for the same instance.
pub(super) fn persist_local_session(
    wire: &mut Wire,
    session: &SessionHandle,
    target: &Target<'_>,
) -> Result<(), HostCliError> {
    let handle = SessionHandle::new(session.expose().into()).expect("a live handle");
    let created =
        match wire.call_answer::<CliSessionCreate>(&CliSessionCreateParams { session: handle }, None)? {
            Ok(created) => created,
            Err(code) => return Err(refused_by("saving the CLI session", code)),
        };
    let path = local_session::default_path().map_err(|err| {
        revoke_local_token_best_effort(wire, created.token.expose());
        HostCliError::runtime(err)
    })?;
    let entry = LocalSession {
        instance_id: target.instance_id.to_owned(),
        instance_name: target.name.map(str::to_owned),
        account: created.account,
        token: created.token.expose().to_owned(),
        idle_expires_at_ms: created.idle_expires_at_ms,
    };
    match local_session::save_entry(&path, entry) {
        Ok(Some(replaced)) => {
            revoke_local_token_best_effort(wire, &replaced.token);
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(err) => {
            revoke_local_token_best_effort(wire, created.token.expose());
            Err(HostCliError::runtime(format!(
                "could not save CLI session: {err}"
            )))
        }
    }
}

/// Attempts to resume a saved local CLI session for `target.instance_id` on `wire`.
/// Returns `Ok(None)` if no saved session exists; fails closed with actionable `agentic-org sign-in`
/// guidance if the saved session expired or was revoked.
pub(super) fn try_resume_saved_local_session(
    wire: &mut Wire,
    target: &Target<'_>,
) -> Result<Option<SessionHandle>, HostCliError> {
    let path = local_session::default_path()?;
    let Some(saved) = local_session::load_for_instance(&path, target.instance_id)
        .map_err(|err| HostCliError::runtime(format!("could not read saved CLI session: {err}")))?
    else {
        return Ok(None);
    };
    let Ok(token) = SessionHandle::new(saved.token.clone()) else {
        let _ = local_session::remove_for_instance(&path, target.instance_id);
        return Err(
            HostCliError::auth("saved CLI session is invalid or corrupted")
                .with_code(ErrorCode::NotAuthorized)
                .with_help("Run `agentic-org sign-in` to sign in again."),
        );
    };
    match wire.call_answer::<CliSessionResume>(&CliSessionResumeParams { token }, None)? {
        Ok(signed) => Ok(Some(signed.session)),
        Err(ErrorCode::NotAuthorized) => {
            let _ = local_session::remove_for_instance(&path, target.instance_id);
            Err(
                HostCliError::auth("saved CLI session has expired or been revoked")
                    .with_code(ErrorCode::NotAuthorized)
                    .with_help("Run `agentic-org sign-in` to sign in again."),
            )
        }
        Err(code) => Err(refused_by("resuming the saved CLI session", code)),
    }
}

/// Authenticates an already-connected `host.sock` `wire` when `session.local` is unavailable:
/// 1. Reuse the saved local CLI session if present (failing closed if expired/revoked).
/// 2. If not signed in and non-interactive, fail closed with an actionable refusal naming
///    `agentic-org sign-in`.
/// 3. If interactive, run browser approval and persist the reusable local CLI session so
///    subsequent commands reuse it without another approval link.
pub(super) fn authenticate_on_wire(
    mut wire: Wire,
    target: &Target<'_>,
    interactive: bool,
    prompt_out: &mut dyn Write,
) -> Result<(Wire, SessionHandle), HostCliError> {
    if let Some(session) = try_resume_saved_local_session(&mut wire, target)? {
        return Ok((wire, session));
    }
    if !interactive {
        return Err(HostCliError::auth("not signed in to this instance")
            .with_code(ErrorCode::NotAuthorized)
            .with_help("Run `agentic-org sign-in` to sign in."));
    }
    let (mut wire, session, _, _) =
        approve_on_wire(wire, APPROVAL_POLL_INTERVAL, APPROVAL_MAX_WAIT, prompt_out)?;
    if let Err(err) = persist_local_session(&mut wire, &session, target) {
        end_session(&mut wire, &session);
        return Err(err);
    }
    Ok((wire, session))
}

/// Establishes an authenticated `host.sock` session for a CLI command:
/// - `--login <user>` -> verified-host password sign-in (`account.verify`).
/// - no `--login` -> `session.local` (instant on local authless HTTP), then saved local CLI
///   session (`cli.session.resume`), then interactive browser approval (`cli.approval.*`,
///   persisting the reusable session) or an actionable refusal when non-interactive.
pub(super) fn connect_cli_session(
    target: &Target<'_>,
    login: Option<&str>,
    interactive: bool,
    password: AskPassword<'_>,
    prompt_out: &mut dyn Write,
) -> Result<(Wire, SessionHandle), HostCliError> {
    if let Some(user) = login {
        return connect_and_sign_in(target, user, password);
    }
    let mut wire = connect_local_peer(target)?;
    match wire.call_answer::<SessionLocal>(&SessionLocalParams {}, None)? {
        Ok(signed) => Ok((wire, signed.session)),
        Err(ErrorCode::NotAuthorized) => {
            authenticate_on_wire(wire, target, interactive, prompt_out)
        }
        Err(code) => Err(refused_by("local sign-in", code)),
    }
}

/// Password sign-in (`account.verify`) on a host this command could identify.
pub(super) fn connect_and_sign_in(
    target: &Target<'_>,
    login: &str,
    password: AskPassword<'_>,
) -> Result<(Wire, SessionHandle), HostCliError> {
    let mut wire = connect_for_secrets(target.socket, target.instance_id, target.name)?;
    let password = password().map_err(HostCliError::password)?;
    let signed = match wire.call_answer::<AccountVerify>(
        &AccountVerifyParams {
            login: login.to_owned(),
            password,
        },
        None,
    )? {
        Ok(signed) => signed,
        Err(code) => return Err(sign_in_refused(code, "invalid login or password")),
    };
    let session = SessionHandle::new(signed.session.expose().into()).expect("a live handle");
    Ok((wire, session))
}

/// Revokes and removes all saved local `host.sock` CLI sessions (`agentic-org logout`).
/// Returns `(any_revoked_on_host, any_local_entry_removed)`.
pub fn logout_local_sessions() -> Result<(bool, bool), HostCliError> {
    let path = local_session::default_path()?;
    let removed = local_session::remove_all(&path)
        .map_err(|err| HostCliError::runtime(format!("could not remove local CLI session: {err}")))?;
    let mut any_revoked = false;
    for entry in &removed {
        let name = entry.instance_name.as_deref();
        let Ok(paths) = org_host::human::paths(name) else {
            continue;
        };
        let Ok((_, id, socket)) = registered(&paths, name) else {
            continue;
        };
        if id != entry.instance_id {
            continue;
        }
        let target = Target {
            socket: &socket,
            instance_id: &id,
            name,
        };
        if let Ok(mut wire) = connect_local_peer(&target) {
            if let Ok(token) = SessionHandle::new(entry.token.clone()) {
                if wire
                    .call_answer::<CliSessionRevoke>(&CliSessionRevokeParams { token }, None)
                    .is_ok_and(|res| res.is_ok())
                {
                    any_revoked = true;
                }
            }
        }
    }
    Ok((any_revoked, !removed.is_empty()))
}

/// Runs the browser-approved sign-in flow over an already-verified `host.sock` [`Wire`],
/// writing the one-time approval link to `out` (the prompt stream).
pub(super) fn approve_on_wire(
    mut wire: Wire,
    poll_interval: Duration,
    max_wait: Duration,
    out: &mut dyn Write,
) -> Result<(Wire, SessionHandle, String, Vec<LinkedOrg>), HostCliError> {
    let created = match wire.call_answer::<CliApprovalCreate>(&CliApprovalCreateParams {}, None)? {
        Ok(created) => created,
        Err(ErrorCode::NotAuthorized) => {
            return Err(HostCliError::refused(
                ErrorCode::NotAuthorized,
                "the host refused terminal sign-in approval",
            ))
        }
        Err(code) => return Err(refused_by("terminal sign-in", code)),
    };
    writeln!(
        out,
        "Open this approval link in a signed-in browser (expires in 10 minutes):\n  {}",
        created.url.expose()
    )
    .map_err(|e| HostCliError::runtime(format!("could not show the approval link: {e}")))?;
    let _ = out.flush();

    let deadline = Instant::now() + max_wait;
    loop {
        match wire.call_answer::<CliApprovalPoll>(
            &CliApprovalPollParams {
                approval_id: created.approval_id.clone(),
            },
            None,
        )? {
            Ok(CliApprovalPollResult::Pending) => {
                if Instant::now() >= deadline {
                    return Err(HostCliError::auth(
                        "approval link expired before it was approved; run the command again",
                    ));
                }
                std::thread::sleep(poll_interval);
            }
            Ok(CliApprovalPollResult::Approved {
                session,
                account,
                orgs,
                ..
            }) => return Ok((wire, session, account, orgs)),
            Ok(CliApprovalPollResult::Declined) => {
                return Err(HostCliError::auth(
                    "terminal sign-in was declined in the browser",
                ))
            }
            Ok(CliApprovalPollResult::Expired) => {
                return Err(HostCliError::auth(
                    "approval link expired; run the command again",
                ))
            }
            Err(ErrorCode::NotAuthorized) => {
                return Err(HostCliError::refused(
                    ErrorCode::NotAuthorized,
                    "terminal sign-in approval is not authorized",
                ))
            }
            Err(code) => return Err(refused_by("the terminal sign-in check", code)),
        }
    }
}
