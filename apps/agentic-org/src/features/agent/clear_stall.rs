//! `agentic-org agent clear-stall --member <@handle|id>` (`TASK-410`): clears an agent's stall
//! lock or recovery hold (`member.session_clear_stall`), the same call, and so the same
//! owner-only authorization, as `POST /api/v1/organizations/{org}/agents/{id}/clear-stall`.

use clap::Parser;
use clap_complete::engine::ArgValueCompleter;
use org_agent_cli::OfficeTransport;
use org_cli_shell::context::ExecutionContext;
use org_proto::sessions::{MemberSessionClearStall, MemberSessionClearStallParams};
use org_proto::Call;

use super::common::{
    merge_inner_modes, merge_selector, open_channel, parse_verb_args, refusal_to_cli,
    validate_member,
};
use super::export::json_only;
use crate::args::InstanceArgs;
use crate::completers;
use crate::error::CliError;
use crate::selection;

const ABOUT: &str = "Clear an agent's stall lock or recovery hold\n\
Use when: `session inspect` or `who` shows an agent stalled or `recovery_required` and you have \
checked that its last turn left nothing half-done. Owner only.";

const EXAMPLES: &str = "Examples:
  agentic-org agent clear-stall --member @ada";

#[derive(Parser, Debug)]
#[command(
    name = "agentic-org agent clear-stall",
    about = ABOUT,
    after_help = EXAMPLES,
    disable_version_flag = true,
    max_term_width = 100
)]
pub(crate) struct ClearStallArgs {
    /// Agent @handle, handle, or employee UUIDv7
    #[arg(long, value_name = "MEMBER")]
    pub(crate) member: String,
    /// The office to act on [default: AGENTIC_ORG_OFFICE, agentic-org.toml, saved context, or host default]
    #[arg(long, value_name = "OFFICE_ID", add = ArgValueCompleter::new(completers::offices))]
    pub(crate) office: Option<String>,
    #[command(flatten)]
    pub(crate) instance: InstanceArgs,
    /// Print the result as JSON on standard output, and errors as JSON on standard error
    #[arg(long)]
    pub(crate) json: bool,
}

pub(crate) fn run(raw_args: &[String], ctx: &mut ExecutionContext) -> Result<(), CliError> {
    run_with_defaults(None, None, raw_args, ctx)
}

pub(crate) fn run_after_sign_in(
    sign_in_instance: Option<&str>,
    sign_in_office: Option<&str>,
    raw_args: &[String],
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    run_with_defaults(sign_in_instance, sign_in_office, raw_args, ctx)
}

fn run_with_defaults(
    default_instance: Option<&str>,
    default_office: Option<&str>,
    raw_args: &[String],
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let Some(args) =
        parse_verb_args::<ClearStallArgs>("agentic-org agent clear-stall", raw_args, ctx)?
    else {
        return Ok(());
    };
    merge_inner_modes(
        &json_only(args.json, "agentic-org agent clear-stall --help"),
        ctx,
    )?;
    let member = validate_member(&args.member)?.to_owned();
    let instance = merge_selector(
        "--instance",
        default_instance,
        args.instance.name.as_deref(),
    )?;
    let office = merge_selector("--office", default_office, args.office.as_deref())?;
    let target = selection::select(instance, office)?;
    let mut transport = open_channel(target.explicit_instance(), target.explicit_office())?;
    execute(&member, &mut transport, ctx)
}

fn execute<T: OfficeTransport + ?Sized>(
    member: &str,
    transport: &mut T,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let params = MemberSessionClearStallParams {
        command_id: command_id()?,
        employee_id: member.to_owned(),
    };
    let raw_params =
        serde_json::to_value(params).map_err(|e| CliError::failed("cli::encode", e.to_string()))?;
    let raw = transport
        .call_method(MemberSessionClearStall::METHOD, raw_params)
        .map_err(refusal_to_cli)?;
    if ctx.modes().json {
        ctx.out(&format!("{raw}\n"))?;
    } else if raw["recovery_required"].as_bool() == Some(true) {
        ctx.note(&format!(
            "{member} still needs recovery: a live session handle remains. Stop it, then run this again."
        ));
    } else {
        ctx.success(&format!("Cleared the stall hold on {member}."));
    }
    Ok(())
}

/// A per-invocation UUIDv7 command ID for the office's replay cache.
fn command_id() -> Result<String, CliError> {
    org_agent_cli::try_new_uuid_v7().ok_or_else(|| {
        CliError::failed(
            "cli::command_id",
            "could not generate a command id".to_owned(),
        )
    })
}

#[cfg(test)]
#[path = "clear_stall_tests.rs"]
mod tests;
