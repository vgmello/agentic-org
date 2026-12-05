//! Hidden internal `agentic-org domain` helpers (`_apply-root` and `_router`).

use std::path::PathBuf;

use clap::Args;

use crate::error::CliError;

#[derive(Args, Debug)]
pub(super) struct ApplyRootArgs {
    /// Path to the owner-only JSON root-apply specification file.
    #[arg(long, value_name = "PATH")]
    spec: PathBuf,
}

#[derive(Args, Debug)]
pub(super) struct RouterArgs {
    /// Path to the machine-wide local-ingress state directory (`<app_base>/local-ingress`).
    #[arg(long, value_name = "PATH")]
    state_dir: PathBuf,
}

pub(super) fn apply_root(args: ApplyRootArgs) -> Result<(), CliError> {
    org_host_setup::domain_apply_root(&args.spec)?;
    Ok(())
}

pub(super) fn router(args: RouterArgs) -> Result<(), CliError> {
    org_host_setup::domain_router(&args.state_dir)?;
    Ok(())
}
