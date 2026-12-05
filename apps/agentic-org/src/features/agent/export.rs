//! `agentic-org agent export --member <@handle|id> [--out FILE] [--max-kb N]` (`TASK-391`):
//! writes an agent's latest conversation as one plain document another session, on any
//! runtime, can import (`member.conversation_export`). The file is written owner-only (0600).

use std::path::PathBuf;

use clap::Parser;
use clap_complete::engine::ArgValueCompleter;
use org_agent_cli::OfficeTransport;
use org_cli_shell::context::ExecutionContext;
use org_proto::conversation::{
    ConversationExportResult, MemberConversationExport, MemberConversationExportParams,
    MAX_CARRYOVER_BYTES,
};
use org_proto::Call;

use super::common::{
    merge_inner_modes, merge_selector, open_channel, parse_verb_args, refusal_to_cli,
    validate_member, InnerModes,
};
use crate::args::InstanceArgs;
use crate::completers;
use crate::error::CliError;
use crate::selection;

const ABOUT: &str = "Export an agent's conversation as one document another session can import\n\
Use when: carrying an agent's conversation over to a fresh session or another runtime \
(the summary, then every later user and assistant turn as text; tools and thinking dropped, secrets redacted).";

const EXAMPLES: &str = "Examples:
  agentic-org agent export --member @ada --out ada.md
  agentic-org agent export --member @ada --out ada.md --max-kb 512";

#[derive(Parser, Debug)]
#[command(
    name = "agentic-org agent export",
    about = ABOUT,
    after_help = EXAMPLES,
    disable_version_flag = true,
    max_term_width = 100
)]
pub(crate) struct ExportArgs {
    /// Agent @handle, handle, or employee UUIDv7
    #[arg(long, value_name = "MEMBER")]
    pub(crate) member: String,
    /// Write the document to FILE (owner-only); standard output when omitted
    #[arg(long, value_name = "FILE")]
    pub(crate) out: Option<PathBuf>,
    /// Document budget in KiB (at most 4096, the default); the oldest turns are dropped to fit
    #[arg(long, value_name = "N")]
    pub(crate) max_kb: Option<u32>,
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
    let Some(args) = parse_verb_args::<ExportArgs>("agentic-org agent export", raw_args, ctx)?
    else {
        return Ok(());
    };
    merge_inner_modes(
        &json_only(args.json, "agentic-org agent export --help"),
        ctx,
    )?;
    let member = validate_member(&args.member)?.to_owned();
    let max_bytes = match args.max_kb {
        None => None,
        Some(kb) if kb > 0 && kb as usize * 1024 <= MAX_CARRYOVER_BYTES => Some(kb * 1024),
        Some(_) => {
            return Err(CliError::usage("--max-kb must be between 1 and 4096")
                .with_help("Omit --max-kb for the whole conversation, or pass a smaller budget for a model with a small context."))
        }
    };
    let instance = merge_selector(
        "--instance",
        default_instance,
        args.instance.name.as_deref(),
    )?;
    let office = merge_selector("--office", default_office, args.office.as_deref())?;
    let target = selection::select(instance, office)?;
    let mut transport = open_channel(target.explicit_instance(), target.explicit_office(), ctx)?;
    let (document, result) = fetch_document(&mut transport, &member, max_bytes)?;
    let Some(out) = args.out else {
        if ctx.modes().json {
            let doc = serde_json::json!({
                "document": document,
                "bytes": document.len(),
                "digest": result.digest,
                "turns": result.turns,
                "dropped_turns": result.dropped_turns,
                "format": result.format,
            });
            ctx.out(&format!("{doc}\n"))?;
        } else {
            ctx.out(&document)?;
        }
        return Ok(());
    };
    org_platform::fs::write_owner_only_file(&out, document.as_bytes())
        .map_err(|e| CliError::failed("cli::write", e.to_string()))?;
    let summary = format!(
        "Wrote {} ({} KiB, {} turns, {} older turns dropped).",
        out.display(),
        document.len() / 1024,
        result.turns,
        result.dropped_turns
    );
    if ctx.modes().json {
        let receipt = serde_json::json!({
            "out": out.display().to_string(),
            "bytes": document.len(),
            "turns": result.turns,
            "dropped_turns": result.dropped_turns,
            "format": result.format,
        });
        ctx.out(&format!("{receipt}\n"))?;
    } else {
        ctx.success(&summary);
    }
    Ok(())
}

/// Reads the document part by part (each under one wire frame) and checks every part names the
/// same document and the whole hashes to it.
fn fetch_document<T: OfficeTransport + ?Sized>(
    transport: &mut T,
    member: &str,
    max_bytes: Option<u32>,
) -> Result<(String, ConversationExportResult), CliError> {
    let mut document = String::new();
    let mut offset = 0;
    let mut digest = None;
    loop {
        let params = MemberConversationExportParams {
            employee_id: member.to_owned(),
            session_id: None,
            max_bytes,
            offset: Some(offset),
            digest: digest.clone(),
        };
        let raw_params = serde_json::to_value(params)
            .map_err(|e| CliError::failed("cli::encode", e.to_string()))?;
        let raw = transport
            .call_method(MemberConversationExport::METHOD, raw_params)
            .map_err(refusal_to_cli)?;
        let mut result: ConversationExportResult = serde_json::from_value(raw)
            .map_err(|e| CliError::failed("cli::decode", e.to_string()))?;
        document.push_str(&std::mem::take(&mut result.part));
        digest.get_or_insert_with(|| result.digest.clone());
        match result.next_offset {
            Some(next) if next > offset => offset = next,
            Some(_) => return Err(CliError::failed("cli::decode", "export did not advance")),
            None if org_agent_cli::sha256_hex(document.as_bytes()) == result.digest => {
                return Ok((document, result))
            }
            None => {
                return Err(CliError::failed(
                    "cli::changed",
                    "the conversation changed during the export; run the export again",
                ))
            }
        }
    }
}

/// The inner modes of a verb that only takes `--json`.
pub(super) fn json_only(json: bool, help_cmd: &'static str) -> InnerModes<'static> {
    InnerModes {
        json,
        quiet: false,
        format: None,
        dry_run: false,
        no_input: false,
        no_color: false,
        color: None,
        help_cmd,
    }
}
