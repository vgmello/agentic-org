//! `agentic-org agent import --member <@handle|id> --from FILE` (`TASK-391`): stores a
//! conversation document the agent's next session opens with, as a fresh session
//! (`member.conversation_import`). Only the owner or a manager of the agent may import.

use std::io::Read;
use std::path::PathBuf;

use clap::Parser;
use clap_complete::engine::ArgValueCompleter;
use org_agent_cli::OfficeTransport;
use org_cli_shell::context::ExecutionContext;
use org_proto::conversation::{
    MemberConversationImport, MemberConversationImportParams, MAX_CARRYOVER_BYTES,
    MAX_CARRYOVER_PART_BYTES,
};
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

const ABOUT: &str = "Import a conversation document as the opening of an agent's next session\n\
Use when: continuing an agent's previous conversation (from `agent export`) in a fresh \
session, on the same or another runtime.";

const EXAMPLES: &str = "Examples:
  agentic-org agent import --member @ada --from ada.md";

const TOO_LARGE_HINT: &str = "Export it again with a smaller --max-kb, for example `agentic-org agent export --member @<handle> --out FILE --max-kb 2048`.";

#[derive(Parser, Debug)]
#[command(
    name = "agentic-org agent import",
    about = ABOUT,
    after_help = EXAMPLES,
    disable_version_flag = true,
    max_term_width = 100
)]
pub(crate) struct ImportArgs {
    /// Agent @handle, handle, or employee UUIDv7
    #[arg(long, value_name = "MEMBER")]
    pub(crate) member: String,
    /// The document to import (from `agent export`)
    #[arg(long, value_name = "FILE")]
    pub(crate) from: PathBuf,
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
    let Some(args) = parse_verb_args::<ImportArgs>("agentic-org agent import", raw_args, ctx)?
    else {
        return Ok(());
    };
    merge_inner_modes(
        &json_only(args.json, "agentic-org agent import --help"),
        ctx,
    )?;
    let member = validate_member(&args.member)?.to_owned();
    let document = read_document(&args.from)?;
    let instance = merge_selector(
        "--instance",
        default_instance,
        args.instance.name.as_deref(),
    )?;
    let office = merge_selector("--office", default_office, args.office.as_deref())?;
    let target = selection::select(instance, office)?;
    let mut transport = open_channel(target.explicit_instance(), target.explicit_office(), ctx)?;
    let raw = send_document(&mut transport, &member, &document)?;
    if ctx.modes().json {
        ctx.out(&format!("{raw}\n"))?;
    } else {
        ctx.success(&format!(
            "Imported the conversation for {member}; its next session starts fresh with it."
        ));
    }
    Ok(())
}

/// Sends `document` in parts under one wire frame each; the last part carries its digest and
/// commits it.
fn send_document<T: OfficeTransport + ?Sized>(
    transport: &mut T,
    member: &str,
    document: &str,
) -> Result<serde_json::Value, CliError> {
    let digest = org_agent_cli::sha256_hex(document.as_bytes());
    let mut start = 0;
    loop {
        let mut end = (start + MAX_CARRYOVER_PART_BYTES).min(document.len());
        while !document.is_char_boundary(end) {
            end -= 1;
        }
        let last = end == document.len();
        let params = MemberConversationImportParams {
            command_id: command_id(),
            employee_id: member.to_owned(),
            offset: start as u64,
            part: document[start..end].to_owned(),
            digest: last.then(|| digest.clone()),
        };
        let raw_params = serde_json::to_value(params)
            .map_err(|e| CliError::failed("cli::encode", e.to_string()))?;
        let raw = transport
            .call_method(MemberConversationImport::METHOD, raw_params)
            .map_err(refusal_to_cli)?;
        if last {
            return Ok(raw);
        }
        start = end;
    }
}

/// Reads `path`, refusing a document over the carry-over cap.
fn read_document(path: &PathBuf) -> Result<String, CliError> {
    let file = std::fs::File::open(path).map_err(|e| {
        CliError::usage(format!("could not read {}: {e}", path.display()))
            .with_help("Pass the file `agentic-org agent export --out` wrote.")
    })?;
    let mut document = String::new();
    file.take(MAX_CARRYOVER_BYTES as u64 + 1)
        .read_to_string(&mut document)
        .map_err(|e| CliError::usage(format!("could not read {}: {e}", path.display())))?;
    if document.len() > MAX_CARRYOVER_BYTES {
        return Err(CliError::usage(format!(
            "{} is larger than {} KiB",
            path.display(),
            MAX_CARRYOVER_BYTES / 1024
        ))
        .with_help(TOO_LARGE_HINT));
    }
    if document.trim().is_empty() {
        return Err(CliError::usage(format!("{} is empty", path.display()))
            .with_help("Pass the file `agentic-org agent export --out` wrote."));
    }
    Ok(document)
}

/// A per-invocation command ID for the office's replay cache.
fn command_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("conversation-import-{}-{nanos}", std::process::id())
}
