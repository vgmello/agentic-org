//! `agentic-org github status [--json]` (`ADR-0051`).

use clap::Args;
use clap_complete::engine::ArgValueCompleter;
use org_cli_shell::context::ExecutionContext;
use org_proto::github::GitHubConnectionStatus;
use org_proto::Empty;

use super::{call_typed, open_client, render_account_view, GitHubRpcClient};
use crate::args::InstanceArgs;
use crate::completers;
use crate::error::CliError;

pub(super) const EXAMPLES: &str = "Examples:
  agentic-org github status
  agentic-org github status --json";

#[derive(Args, Debug)]
pub(crate) struct StatusArgs {
    /// The office to inspect [default: AGENTIC_ORG_OFFICE, agentic-org.toml, saved context, or host default]
    #[arg(long, value_name = "OFFICE_ID", add = ArgValueCompleter::new(completers::offices))]
    pub(super) office: Option<String>,
    #[command(flatten)]
    pub(super) instance: InstanceArgs,
}

pub(super) fn run(args: StatusArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    if ctx.modes().dry_run {
        return Err(CliError::usage("`github status` does not take --dry-run")
            .with_help("agentic-org github status --help"));
    }
    let mut client = open_client(args.instance.name.as_deref(), args.office.as_deref())?;
    run_with_client(client.as_mut(), ctx)
}

pub(super) fn run_with_client(
    client: &mut dyn GitHubRpcClient,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let status = call_typed::<GitHubConnectionStatus>(client, &Empty {})?;
    render_account_view(&status, ctx)
}
