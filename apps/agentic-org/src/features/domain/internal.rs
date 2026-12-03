//! Hidden internal `agentic-org domain` helpers (`_apply-root` and `_fd-holder`).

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
pub(super) struct FdHolderArgs {
    /// Path to the owner-only Unix bridge socket served to `org-host`.
    #[arg(long, value_name = "PATH")]
    socket: PathBuf,
}

pub(super) fn apply_root(args: ApplyRootArgs) -> Result<(), CliError> {
    org_host_setup::domain_apply_root(&args.spec)?;
    Ok(())
}

pub(super) fn fd_holder(args: FdHolderArgs) -> Result<(), CliError> {
    org_host_setup::domain_fd_holder(&args.socket)?;
    Ok(())
}
