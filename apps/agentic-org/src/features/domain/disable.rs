//! `agentic-org domain disable`: disable `https://agentic-org.internal` and revert to Tier-1 HTTP.

use clap::Args;
use org_cli_shell::context::ExecutionContext;

use super::render_view;
use crate::args::InstanceArgs;
use crate::error::CliError;
use crate::selection;

#[derive(Args, Debug)]
pub(super) struct DisableArgs {
    /// The service user whose instance root acts on (when run via root without sudo)
    #[arg(long, value_name = "USER")]
    user: Option<String>,
    #[command(flatten)]
    instance: InstanceArgs,
}

pub(super) fn run(args: DisableArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    let target = selection::select(args.instance.name.as_deref(), None)?;
    let view = org_host_setup::domain_disable(target.instance(), args.user.as_deref())?;
    render_view(&view, ctx)?;
    if view.headless_fallback_command.is_some() {
        return Err(CliError::Exited(1));
    }
    Ok(())
}
