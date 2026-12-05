//! `agentic-org github disconnect [--yes] [--dry-run] [--json]` (`ADR-0051`).

use clap::Args;
use clap_complete::engine::ArgValueCompleter;
use org_cli_shell::context::ExecutionContext;
use org_cli_shell::prompt::require_confirmation;
use org_proto::github::{GitHubConnectionDisconnect, GITHUB_APPLICATIONS_SETTINGS_URL};
use org_proto::Empty;
use serde_json::json;

use super::{call_typed, open_client, GitHubRpcClient};
use crate::args::{InstanceArgs, YesArgs};
use crate::completers;
use crate::error::CliError;
use crate::view::{self, column, Column, Show};

pub(super) const EXAMPLES: &str = "Examples:
  agentic-org github disconnect --dry-run
  agentic-org github disconnect --yes
  agentic-org github disconnect --yes --json";

const DISCONNECT_FIELDS: [Column; 2] = [
    column("state", "state", Show::Status),
    column("revoke_note", "revoke_note", Show::Plain),
];

#[derive(Args, Debug)]
pub(crate) struct DisconnectArgs {
    #[command(flatten)]
    pub(super) yes: YesArgs,
    /// The office to disconnect [default: AGENTIC_ORG_OFFICE, agentic-org.toml, saved context, or host default]
    #[arg(long, value_name = "OFFICE_ID", add = ArgValueCompleter::new(completers::offices))]
    pub(super) office: Option<String>,
    #[command(flatten)]
    pub(super) instance: InstanceArgs,
}

pub(super) fn run(args: DisconnectArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    let plan = json!({
        "action": "github_disconnect",
        "office_id": args.office,
        "revoke_url": GITHUB_APPLICATIONS_SETTINGS_URL,
    });
    if !confirm_or_dry_run(ctx, &plan)? {
        return Ok(());
    }
    let mut client = open_client(args.instance.name.as_deref(), args.office.as_deref())?;
    run_with_client(client.as_mut(), ctx)
}

pub(super) fn confirm_or_dry_run(
    ctx: &mut ExecutionContext,
    plan: &serde_json::Value,
) -> Result<bool, CliError> {
    if ctx.modes().dry_run {
        ctx.render_dry_run(
            "would disconnect the organization's GitHub agent account",
            plan,
        )?;
        return Ok(false);
    }
    require_confirmation(
        ctx,
        "Disconnect the organization's GitHub agent account and delete the stored token",
    )?;
    Ok(true)
}

pub(super) fn run_with_client(
    client: &mut dyn GitHubRpcClient,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let result = call_typed::<GitHubConnectionDisconnect>(client, &Empty {})?;
    let payload = view::json(&result)?;
    view::detail(ctx, &payload, &payload, "state", &DISCONNECT_FIELDS)?;
    ctx.success(&result.revoke_note);
    Ok(())
}
