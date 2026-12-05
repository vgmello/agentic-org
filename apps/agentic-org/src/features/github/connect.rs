//! `agentic-org github connect [--no-wait] [--json]` (`ADR-0051`).

use std::io::Write as _;
use std::time::Duration;

use clap::Args;
use clap_complete::engine::ArgValueCompleter;
use org_cli_shell::context::ExecutionContext;
use org_proto::github::{
    GitHubConnectionError, GitHubConnectionStart, GitHubConnectionStartResult,
    GitHubConnectionState, GitHubConnectionStatus, GITHUB_APP_INSTALL_URL,
};
use org_proto::Empty;
use serde_json::json;

use super::{call_typed, open_client, render_account_view, GitHubRpcClient};
use crate::args::InstanceArgs;
use crate::completers;
use crate::error::CliError;
use crate::view::{self, column, Column, Show};

pub(super) const EXAMPLES: &str = "Examples:
  agentic-org github connect
  agentic-org github connect --no-wait
  agentic-org github connect --no-wait --json";

const MAX_POLL_ITERATIONS: usize = 600;

const START_FIELDS: [Column; 5] = [
    column("state", "state", Show::Status),
    column("user_code", "user_code", Show::Name),
    column("verification_uri", "verification_uri", Show::Plain),
    column("expires_at", "expires_at", Show::Dim),
    column("install_url", "install_url", Show::Plain),
];

#[derive(Args, Debug)]
pub(crate) struct ConnectArgs {
    /// Start the device flow and return immediately without polling until completion
    #[arg(long)]
    pub(super) no_wait: bool,
    /// The HQ office to connect [default: AGENTIC_ORG_OFFICE, agentic-org.toml, saved context, or host default]
    #[arg(long, value_name = "OFFICE_ID", add = ArgValueCompleter::new(completers::offices))]
    pub(super) office: Option<String>,
    #[command(flatten)]
    pub(super) instance: InstanceArgs,
}

pub(super) fn format_instructions(started: &GitHubConnectionStartResult) -> String {
    format!(
        "Sign in to GitHub as the organization's machine account (not your personal account).\n\
         Open: {}\n\
         Enter code: {} (expires at {})\n\
         Install the Agentic Org GitHub App on your repositories if not already installed:\n  {}\n",
        started.verification_uri, started.user_code, started.expires_at, GITHUB_APP_INSTALL_URL
    )
}

pub(super) fn run(args: ConnectArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    if ctx.modes().dry_run {
        return Err(CliError::usage("`github connect` does not take --dry-run")
            .with_help("agentic-org github connect --help"));
    }
    let mut client = open_client(args.instance.name.as_deref(), args.office.as_deref())?;
    let mut sleep = std::thread::sleep;
    run_with_client(args.no_wait, client.as_mut(), ctx, &mut sleep)
}

pub(super) fn run_with_client(
    no_wait: bool,
    client: &mut dyn GitHubRpcClient,
    ctx: &mut ExecutionContext,
    sleep: &mut dyn FnMut(Duration),
) -> Result<(), CliError> {
    let started = call_typed::<GitHubConnectionStart>(client, &Empty {})?;
    let instructions = format_instructions(&started);

    if no_wait {
        if ctx.modes().json || ctx.modes().format.is_some() || ctx.modes().quiet {
            let payload = json!({
                "state": "pending",
                "user_code": started.user_code,
                "verification_uri": started.verification_uri,
                "expires_at": started.expires_at,
                "interval_secs": started.interval_secs,
                "install_url": GITHUB_APP_INSTALL_URL,
            });
            return view::detail(ctx, &payload, &payload, "user_code", &START_FIELDS);
        }
        ctx.out(&format!(
            "{instructions}Run `agentic-org github status` to finish and check the connection.\n"
        ))?;
        return Ok(());
    }

    // In structured output modes, print the human verification prompt on stderr so stdout stays
    // a single valid JSON/YAML/compact document containing the final AccountView.
    if ctx.modes().json || ctx.modes().format.is_some() || ctx.modes().quiet {
        let _ = writeln!(
            std::io::stderr(),
            "{instructions}Waiting for GitHub authorization..."
        );
    } else {
        ctx.out(&format!(
            "{instructions}Waiting for GitHub authorization...\n"
        ))?;
    }

    let interval = Duration::from_secs(started.interval_secs.max(1));
    for _ in 0..MAX_POLL_ITERATIONS {
        sleep(interval);
        let status = call_typed::<GitHubConnectionStatus>(client, &Empty {})?;
        match status.state {
            GitHubConnectionState::Pending => continue,
            GitHubConnectionState::Connected => {
                render_account_view(&status, ctx)?;
                if let Some(login) = status.login.as_deref() {
                    ctx.success(&format!("Connected GitHub agent account @{login}."));
                }
                return Ok(());
            }
            GitHubConnectionState::Disconnected => {
                return Err(disconnected_error(status.last_error));
            }
        }
    }
    Err(CliError::failed(
        "github::timeout",
        "Timed out waiting for GitHub device authorization.",
    ))
}

fn disconnected_error(last_error: Option<GitHubConnectionError>) -> CliError {
    match last_error {
        Some(GitHubConnectionError::Expired) => CliError::failed(
            "github::expired",
            "GitHub device code expired before authorization completed.",
        )
        .with_help("Run `agentic-org github connect` to request a new code."),
        Some(GitHubConnectionError::Denied) => {
            CliError::failed("github::denied", "GitHub authorization was denied.").with_help(
                "Run `agentic-org github connect` when ready to authorize the machine account.",
            )
        }
        Some(GitHubConnectionError::Failed) => {
            CliError::failed("github::failed", "GitHub device authorization failed.")
        }
        None => CliError::failed(
            "github::disconnected",
            "GitHub device flow was cancelled or disconnected.",
        ),
    }
}
