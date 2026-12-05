//! `office join`.

use clap::Args;
use org_cli_shell::context::ExecutionContext;

use crate::args::{InstanceArgs, LoginArgs, YesArgs};
use crate::error::CliError;
use serde_json::json;

use super::guard;
use crate::host;
use crate::selection;
use crate::view::{self, column, Column, Show};

pub(super) const EXAMPLES: &str = "Examples:\n  agentic-org office join --invitation-file ./invite.txt\n  agentic-org office join --invitation-stdin --yes < invite.txt";

#[derive(Args, Debug)]
pub(crate) struct JoinArgs {
    #[command(flatten)]
    pub(super) invitation: super::InvitationArgs,
    #[command(flatten)]
    pub(super) yes: YesArgs,
    #[command(flatten)]
    pub(super) instance: InstanceArgs,
    #[command(flatten)]
    pub(super) login: LoginArgs,
}

pub(super) const JOINED: [Column; 7] = [
    column("office_id", "office_id", Show::Id),
    column("state", "state", Show::Status),
    column("check_code", "check_code", Show::Name),
    column("org_id", "org_id", Show::Plain),
    column("org_name", "org_name", Show::Name),
    column("office_name", "office_name", Show::Plain),
    column("hq_office_id", "hq_office_id", Show::Dim),
];

pub(super) fn run(
    args: JoinArgs,
    remote: &crate::host::RemoteFlags,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let plan = json!({"action": "office_join"});
    if !guard(
        ctx,
        "join this host to the organization as a satellite office",
        &plan,
    )? {
        return Ok(());
    }
    let invitation = args.invitation.read()?;
    let target = selection::select(args.instance.name.as_deref(), None)?;
    let auth = remote.auth(args.login.login.as_deref(), args.instance.name.is_some(), ctx);
    if auth.server.is_none() && auth.tls_pin.is_none() {
        ensure_host_bootstrapped(target.instance())?;
    }
    let joined = org_host_setup::office_join(target.instance(), &auth, invitation, true)?;
    let json = view::json(&joined)?;
    view::detail(ctx, &json, &json, "office_id", &JOINED)?;
    if let Some(code) = json["check_code"].as_str() {
        ctx.note(&format!("Read the check code {code} to HQ's administrator, who approves it with `agentic-org office approve`."));
    }
    Ok(())
}

/// Automatically initializes and starts the local host when `office join` is run on a brand-new
/// satellite machine (`TASK-386`). Skips `.internal` domain enablement and browser open, writes
/// setup progress to stderr so `--json` stdout stays pure JSON, and preserves root refusal and
/// all setup safety checks.
fn ensure_host_bootstrapped(instance_name: Option<&str>) -> Result<(), CliError> {
    bootstrap_if_needed(
        || org_host_setup::instance_is_set_up(instance_name),
        org_host::Config::refuse_root,
        || {
            let platform = host::platform(false)?;
            let request = org_host_setup::Request {
                name: instance_name.map(str::to_owned),
                port: None,
                prompt: None,
                named_port_base: host::named_port_base()?,
                program: host::own_program()?,
                env: host::service_environment()?,
                terminal: false,
                development_keys: host::development_keys()?,
                configuration: None,
                remote_bind: None,
                federation: None,
            };
            let mut err = std::io::stderr();
            org_host_setup::run(&platform, request, &mut err).map(|_| ())
        },
    )
}

pub(super) fn bootstrap_if_needed(
    is_set_up: impl FnOnce() -> bool,
    refuse_root: impl FnOnce() -> Result<(), String>,
    run_setup: impl FnOnce() -> Result<(), String>,
) -> Result<(), CliError> {
    if is_set_up() {
        return Ok(());
    }
    refuse_root().map_err(CliError::from)?;
    run_setup().map_err(CliError::from)
}
