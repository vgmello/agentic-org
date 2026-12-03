//! `agentic-org domain status`: report live local-domain and OS ingress status.

use clap::Args;
use org_cli_shell::context::ExecutionContext;

use super::render_view;
use crate::args::InstanceArgs;
use crate::error::CliError;
use crate::selection;

#[derive(Args, Debug)]
pub(super) struct StatusArgs {
    /// The service user whose instance root inspects (when run via root without sudo)
    #[arg(long, value_name = "USER")]
    user: Option<String>,
    #[command(flatten)]
    instance: InstanceArgs,
}

pub(super) fn run(args: StatusArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    let target = selection::select(args.instance.name.as_deref(), None)?;
    let view = org_host_setup::domain_status(target.instance(), args.user.as_deref())?;
    render_view(&view, ctx)
}
