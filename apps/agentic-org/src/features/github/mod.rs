//! `agentic-org github ...`: connect, inspect, or disconnect the organization's GitHub agent
//! account at HQ via device flow (`ADR-0051`).

mod connect;
mod disconnect;
mod status;
#[cfg(test)]
mod tests;

use std::io;

use clap::{Args, Subcommand};
use org_cli_shell::context::ExecutionContext;
use org_host_setup::ApprovedOfficeChannel;
use org_proto::github::AccountView;
use org_proto::Call;
use serde_json::Value;

use crate::error::CliError;
use crate::selection;
use crate::view::{self, column, Column, Show};

const EXAMPLES: &str = "Examples:
  agentic-org github connect
  agentic-org github connect --no-wait --json
  agentic-org github status --json
  agentic-org github disconnect --dry-run
  agentic-org github disconnect --yes";

const ACCOUNT_FIELDS: [Column; 7] = [
    column("state", "state", Show::Status),
    column("login", "login", Show::Name),
    column("connected_at", "connected_at", Show::Dim),
    column("user_code", "pending.user_code", Show::Plain),
    column("verification_uri", "pending.verification_uri", Show::Plain),
    column("expires_at", "pending.expires_at", Show::Dim),
    column("last_error", "last_error", Show::Status),
];

#[derive(Args, Debug)]
#[command(after_help = EXAMPLES)]
pub(crate) struct GithubArgs {
    #[command(subcommand)]
    pub(crate) command: GithubCommand,
}

#[derive(Subcommand, Debug)]
pub(crate) enum GithubCommand {
    /// Connect the organization's GitHub agent (machine) account at HQ via device flow
    /// Use when: authorizing the organization's GitHub machine account so offices can push and open PRs.
    #[command(verbatim_doc_comment, after_help = connect::EXAMPLES)]
    Connect(connect::ConnectArgs),
    /// Show the connection status of the organization's GitHub agent account
    /// Use when: checking whether the GitHub agent account is connected, pending, or disconnected.
    #[command(verbatim_doc_comment, after_help = status::EXAMPLES)]
    Status(status::StatusArgs),
    /// Disconnect the organization's GitHub agent account and delete the local credential
    /// Use when: removing the stored GitHub agent token from the office vault.
    #[command(verbatim_doc_comment, after_help = disconnect::EXAMPLES)]
    Disconnect(disconnect::DisconnectArgs),
}

impl GithubArgs {
    pub(crate) fn yes(&self) -> bool {
        matches!(&self.command, GithubCommand::Disconnect(args) if args.yes.yes)
    }
}

/// Narrow office-channel transport seam for `github` CLI commands (injectable in unit tests).
pub(super) trait GitHubRpcClient {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, CliError>;
}

struct ApprovedChannelClient(ApprovedOfficeChannel);

impl GitHubRpcClient for ApprovedChannelClient {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, CliError> {
        self.0.call_method(method, params).map_err(|err| {
            let refusal = org_agent_cli::api_refusal(err);
            CliError::Office {
                code: format!("office::{}", org_command::code_name(refusal.code)),
                message: refusal.message,
                hint: (!refusal.hint.is_empty()).then_some(refusal.hint),
                exit: 1,
            }
        })
    }
}

pub(super) fn open_client(
    instance: Option<&str>,
    office: Option<&str>,
) -> Result<Box<dyn GitHubRpcClient>, CliError> {
    let target = selection::select(instance, office)?;
    let channel =
        org_host_setup::open_for_command(target.instance(), target.office(), &mut io::stderr())?;
    Ok(Box::new(ApprovedChannelClient(channel)))
}

pub(super) fn call_typed<C: Call>(
    client: &mut dyn GitHubRpcClient,
    params: &C::Params,
) -> Result<C::Result, CliError> {
    let params_val =
        serde_json::to_value(params).map_err(|e| CliError::failed("cli::encode", e.to_string()))?;
    let raw = client.call_method(C::METHOD, params_val)?;
    serde_json::from_value(raw).map_err(|e| CliError::failed("cli::decode", e.to_string()))
}

pub(super) fn render_account_view(
    view_data: &AccountView,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let payload = view::json(view_data)?;
    view::detail(ctx, &payload, &payload, "state", &ACCOUNT_FIELDS)
}

pub(crate) fn run(args: GithubArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    match args.command {
        GithubCommand::Connect(args) => connect::run(args, ctx),
        GithubCommand::Status(args) => status::run(args, ctx),
        GithubCommand::Disconnect(args) => disconnect::run(args, ctx),
    }
}
