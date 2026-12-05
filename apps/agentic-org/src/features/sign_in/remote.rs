//! Persistent signed-in human CLI over the web gateway. Credentials are never rendered.

mod watch;

use std::io::Read;

use hyper::{header::SET_COOKIE, Method};
use org_agent_cli::OfficeTransport;
use org_cli_shell::context::ExecutionContext;
use org_command::Refusal;
use org_host_setup::{
    remote_http::RemoteClient,
    remote_session::{self, RemoteSession},
};
use org_proto::{
    web::{ReadResponse, SecretText, SessionEstablished, SignInParams, WebError},
    ErrorCode,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{selectors::Selectors, SignInArgs};
use crate::{error::CliError, view};

const SIGN_IN: &str = "/api/v1/session/sign-in";
const SIGN_OUT: &str = "/api/v1/session/sign-out";
const OFFICE_COMMAND: &str = "/api/v1/cli/command";

fn failed(message: impl Into<String>) -> CliError {
    CliError::failed("cli::remote", message)
}
pub(super) fn unavailable(message: impl Into<String>) -> Refusal {
    Refusal::new(
        ErrorCode::Unavailable,
        message.into(),
        "Check your server and sign in again if needed.",
    )
}
pub(super) fn encode(value: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, String> {
    serde_json::to_vec(value)
        .map(Zeroizing::new)
        .map_err(|_| "Cannot encode request".into())
}

pub(super) fn decode<T: DeserializeOwned>(
    client: &RemoteClient,
    response: hyper::Response<hyper::body::Incoming>,
) -> Result<T, Refusal> {
    let status = response.status();
    let body = client.body(response).map_err(unavailable)?;
    let decoded: ReadResponse<T> =
        serde_json::from_slice(&body).map_err(|_| unavailable("Invalid remote response"))?;
    match decoded {
        ReadResponse::Result(data) if status.is_success() => Ok(data),
        ReadResponse::Error(error) => Err(web_refusal(error, status.as_u16())),
        _ => Err(unavailable("Unexpected remote response")),
    }
}

fn web_refusal(error: WebError, status: u16) -> Refusal {
    let code = if status == 401 {
        ErrorCode::NotAuthorized
    } else {
        serde_json::to_value(error.code)
            .ok()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(if status == 403 {
                ErrorCode::NotAuthorized
            } else {
                ErrorCode::Unavailable
            })
    };
    let mut api = match error.conflict {
        Some(conflict) if code == ErrorCode::Conflict => {
            org_proto::ApiError::conflict(error.message, *conflict)
        }
        _ => org_proto::ApiError::new(code, error.message),
    };
    api.retry_after_ms = error.retry_after_ms.map(|ms| ms.get());
    api.field = error
        .field
        .and_then(|field| serde_json::to_value(field).ok())
        .and_then(|value| value.as_str().map(str::to_owned));
    api.rule = error
        .rule
        .and_then(|rule| serde_json::to_value(rule).ok())
        .and_then(|value| value.as_str().map(str::to_owned));
    if status == 401 {
        api = api.with_hint("Run agentic-org sign-in --server again.");
    }
    org_agent_cli::api_refusal(api)
}

fn read_password(from_stdin: bool, ctx: &ExecutionContext) -> Result<SecretText, CliError> {
    let mut password = Zeroizing::new(String::new());
    if from_stdin {
        std::io::stdin()
            .take(16 * 1024 + 1)
            .read_to_string(&mut password)
            .map_err(|_| failed("Cannot read password from stdin"))?;
        if password.len() > 16 * 1024 {
            return Err(CliError::usage("Password input exceeds 16 KiB"));
        }
        if password.ends_with('\n') {
            password.pop();
            if password.ends_with('\r') {
                password.pop();
            }
        }
    } else {
        if !ctx.can_prompt() {
            return Err(CliError::usage(
                "Remote sign-in needs an interactive password or --password-stdin",
            ));
        }
        let typed = org_host::human::password().map_err(org_host_setup::HostCliError::password)?;
        password.push_str(typed.expose());
    }
    SecretText::new(std::mem::take(&mut *password)).map_err(CliError::usage)
}

pub(super) fn sign_in(args: SignInArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    if args.instance_name().is_some() || !args.command().is_empty() || ctx.modes().dry_run {
        return Err(CliError::usage(
            "Remote sign-in selects a server and office; run office commands separately",
        ));
    }
    let server = args.server.as_deref().expect("remote server selected");
    let env_pin = std::env::var("AGENTIC_ORG_TLS_PIN").ok();
    let client = RemoteClient::new(server, args.tls_pin.as_deref().or(env_pin.as_deref()))
        .map_err(CliError::usage)?;
    let login = match args.login.clone() {
        Some(login) => login,
        None => org_cli_shell::prompt::input(ctx, "Account login", None)?,
    };
    let password = read_password(args.password_stdin, ctx)?;
    let response = client
        .request(
            Method::POST,
            SIGN_IN,
            encode(&SignInParams { login, password }).map_err(failed)?,
            None,
        )
        .map_err(failed)?;
    let cookies: Vec<Zeroizing<String>> = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok().map(|s| Zeroizing::new(s.to_owned())))
        .collect();
    let established: SessionEstablished =
        decode(&client, response).map_err(|r| failed(r.message))?;
    let cookie_name = format!(
        "org_session_{}",
        established
            .instance_id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    );
    let mut cookie_values = cookies.iter().filter_map(|header| {
        header
            .split(';')
            .next()
            .and_then(|pair| pair.split_once('='))
            .filter(|(name, _)| *name == cookie_name)
            .map(|(_, value)| value)
    });
    let cookie_value = cookie_values
        .next()
        .filter(|value| {
            value.len() == 43
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .ok_or_else(|| failed("Server omitted its session cookie"))?;
    if cookie_values.next().is_some() {
        return Err(failed("Server returned ambiguous session cookies"));
    }
    let offices: Vec<_> = established
        .organizations
        .iter()
        .flat_map(|org| {
            org.office_ids
                .iter()
                .map(move |office| (&org.org_id, office))
        })
        .collect();
    let selection = match args.office_id() {
        Some(id) => offices
            .iter()
            .find(|(_, office)| office.as_str() == id)
            .copied(),
        None if offices.len() == 1 => offices.first().copied(),
        None => established.account.last_org_id.as_ref().and_then(|last| {
            let mut choices = offices.iter().filter(|(org, _)| *org == last);
            let first = choices.next().copied();
            if choices.next().is_none() {
                first
            } else {
                None
            }
        }),
    };
    let selection = if selection.is_none()
        && args.office_id().is_none()
        && !offices.is_empty()
        && ctx.can_prompt()
    {
        let options: Vec<_> = offices
            .iter()
            .map(|(org, office)| ((*org, *office), office.as_str(), org.as_str()))
            .collect();
        org_cli_shell::prompt::select_on_stderr(
            ctx.stderr_color(),
            "Select an office",
            &options,
            None,
        )
        .ok()
    } else {
        selection
    };
    let (org_id, office_id) = selection.map_or_else(
        || (String::new(), String::new()),
        |(org, office)| (org.clone(), office.clone()),
    );
    let session = RemoteSession {
        server: client.origin().to_owned(),
        tls_pin: client.canonical_pin(),
        instance_id: established.instance_id,
        org_id,
        office_id,
        cookie_name,
        cookie_value: cookie_value.to_owned(),
        proof: established.proof.expose().to_owned(),
        idle_expires_at: established.idle_expires_at,
    };
    if selection.is_none() {
        let _ = revoke(&client, &session);
        return Err(CliError::usage("Select an authorized office with --office"));
    }
    let path = match remote_session::default_path() {
        Ok(path) => path,
        Err(error) => {
            let _ = revoke(&client, &session);
            return Err(failed(error));
        }
    };
    let previous = remote_session::load(&path).ok().flatten();
    if let Err(error) = remote_session::save(&path, &session) {
        let _ = revoke(&client, &session);
        return Err(failed(format!("Cannot save remote session: {error}")));
    }
    if let Some(previous) = previous {
        if let Ok(old_client) = RemoteClient::new(&previous.server, previous.tls_pin.as_deref()) {
            let _ = revoke(&old_client, &previous);
        }
    }
    let data = json!({"account": established.account.login, "server": session.server, "instance_id": session.instance_id, "org_id": session.org_id, "office_id": session.office_id, "idle_expires_at": session.idle_expires_at});
    view::detail(
        ctx,
        &data,
        &data,
        "account",
        &[
            view::column("account", "account", view::Show::Name),
            view::column("server", "server", view::Show::Plain),
            view::column("office", "office_id", view::Show::Id),
        ],
    )
}

fn revoke(client: &RemoteClient, session: &RemoteSession) -> bool {
    client
        .request(
            Method::POST,
            SIGN_OUT,
            Zeroizing::new(b"{}".to_vec()),
            Some(session),
        )
        .is_ok_and(|response| response.status().is_success())
}

pub(crate) fn logout(ctx: &mut ExecutionContext) -> Result<(), CliError> {
    if ctx.modes().dry_run {
        return Err(CliError::usage("logout does not support --dry-run"));
    }
    let path = remote_session::default_path().map_err(failed)?;
    let session = remote_session::load(&path).ok().flatten();
    let remote_revoked = session.as_ref().is_some_and(|session| {
        RemoteClient::new(&session.server, session.tls_pin.as_deref())
            .is_ok_and(|client| revoke(&client, session))
    });
    remote_session::remove(&path)
        .map_err(|error| failed(format!("Cannot remove remote session: {error}")))?;
    let (local_revoked, _) = org_host_setup::logout_local_sessions()?;
    let revoked = remote_revoked || local_revoked;
    let data = json!({"revoked": revoked, "local_session_removed": true});
    view::detail(
        ctx,
        &data,
        &data,
        "local_session_removed",
        &[
            view::column("revoked", "revoked", view::Show::Plain),
            view::column(
                "local session removed",
                "local_session_removed",
                view::Show::Plain,
            ),
        ],
    )
}

pub(super) struct RemoteTransport {
    pub(super) client: RemoteClient,
    pub(super) session: RemoteSession,
    watch: Option<watch::WatchReader>,
}
impl RemoteTransport {
    pub(super) fn from_selection(scanned: &Selectors) -> Result<Option<Self>, CliError> {
        if scanned.instance.is_some() {
            if scanned.server.is_some() || scanned.tls_pin.is_some() {
                return Err(CliError::usage(
                    "--name and --server/--tls-pin cannot be combined",
                ));
            }
            return Ok(None);
        }
        let path = remote_session::default_path().map_err(failed)?;
        let Some(session) = remote_session::load(&path)
            .map_err(|e| failed(format!("Cannot load remote session: {e}")))?
        else {
            if scanned.server.is_some() || scanned.tls_pin.is_some() {
                return Err(CliError::usage(
                    "No remote session saved; run sign-in --server first",
                ));
            }
            return Ok(None);
        };
        let client = RemoteClient::new(
            scanned.server.as_deref().unwrap_or(&session.server),
            scanned.tls_pin.as_deref().or(session.tls_pin.as_deref()),
        )
        .map_err(CliError::usage)?;
        if client.origin() != session.server || client.canonical_pin() != session.tls_pin {
            return Err(CliError::usage(
                "Remote server or TLS pin differs from saved session; run sign-in --server again",
            ));
        }
        if scanned
            .office
            .as_deref()
            .is_some_and(|office| office != session.office_id)
        {
            return Err(CliError::usage(
                "Remote office differs from saved session; sign in to that office first",
            ));
        }
        Ok(Some(Self {
            client,
            session,
            watch: None,
        }))
    }

    pub(super) fn call(&self, method: &str, params: Value) -> Result<Value, Refusal> {
        let body = encode(&json!({"org_id": self.session.org_id, "office_id": self.session.office_id, "method": method, "params": params})).map_err(unavailable)?;
        let response = self
            .client
            .request(Method::POST, OFFICE_COMMAND, body, Some(&self.session))
            .map_err(unavailable)?;
        decode(&self.client, response)
    }
}
impl OfficeTransport for RemoteTransport {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
        if method == "msg.wait" {
            let params: org_proto::msg::MsgWaitParams = serde_json::from_value(params)
                .map_err(|_| unavailable("Invalid watch parameters"))?;
            let mut watch = match self.watch.take() {
                Some(watch) => watch,
                None => watch::WatchReader::open(self, &params)?,
            };
            let response = watch.wait(self, params)?;
            self.watch = Some(watch);
            return serde_json::to_value(response)
                .map_err(|_| unavailable("Cannot encode watch message"));
        }
        self.call(method, params)
    }
}
