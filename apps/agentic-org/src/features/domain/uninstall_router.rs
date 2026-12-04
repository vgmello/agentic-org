//! `agentic-org domain uninstall-router`: uninstall the shared machine-wide local HTTPS router.

use clap::Args;
use org_cli_shell::context::ExecutionContext;

use crate::error::CliError;

#[derive(Args, Debug)]
pub(super) struct UninstallRouterArgs {
    /// The service user whose machine router to uninstall (when run via root without sudo)
    #[arg(long, value_name = "USER")]
    user: Option<String>,
}

pub(super) fn run(args: UninstallRouterArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    org_host_setup::domain_uninstall_router(args.user.as_deref())?;
    if ctx.modes().json {
        ctx.write_json(&serde_json::json!({ "uninstalled": true }))?;
    } else if !ctx.modes().quiet {
        ctx.out("Shared machine local ingress router uninstalled.\n")?;
    }
    Ok(())
}
