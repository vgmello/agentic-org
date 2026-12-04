//! Library entry point for `agent-os` and shared `org-command` execution for `agentic-org`.
//!
//! Keeps `apps/agent-os/src/main.rs` a thin composition root (`AGENTS.md` Rule 1,
//! Non-Negotiable #15). The crate is a two-tier vertical-slice layout
//! (`.agents/rules/architecture-and-layout.md`): `runtime`, the shared headless kernel;
//! `features/<domain>`, one bounded-context slice each; and `registry`, the one composition
//! point. This root composes them and states the narrow public API; none of the three tiers is
//! public (`crates/org-platform/tests/vsa_structure.rs`).

#![forbid(unsafe_code)]

mod features;
mod registry;
mod runtime;

use std::borrow::Cow;
use std::io::{self, BufRead, Write};

use org_command::{Office, Output};

pub use features::session::{CORE_RULES, EXTERNAL_RULES, SESSION_ATTACH_HELP, SKILL_INDEX};
pub use org_command::{validate_input, Command, IfMatch, MutationPolicy};
pub use registry::{catalogue_table, runtime_table, table, MsgWatchPlan, WatchOptions};
pub use runtime::binding::{api_refusal, Binding};
pub use runtime::help::{EXTERNAL_WATCH_NEXT_ACTION, OPERATOR_HIRE_INSTANCE_HINT};
pub use runtime::office::{BoundOffice, WorkspaceConnector};
pub use runtime::transport::{hint_for, OfficeTransport, Refusal, TransportOffice};

/// External ("bring your own agent") workspace sign-in (`TASK-137`, `TASK-211`): direct
/// operator binding ([`external_auth::bind`]), the office-socket calls and key of a workspace
/// ([`external_auth::client`]), its saved state ([`external_auth::store`]), and the
/// `agentic-org` words `agent-os exec` approves with.
pub mod external_auth {
    pub use crate::features::auth::{bind, client, operator_approve_args, store};
}

use features::auth;
use runtime::help::quickstart;

/// Lowercase hex SHA-256 of `bytes`: the digest a conversation carry-over moves under
/// (`TASK-391`).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Reads `AGENT_OS_FORMAT` from the process environment (preserving non-UTF-8 as lossy text so
/// invalid values fail closed instead of being silently ignored).
fn env_format() -> Option<String> {
    std::env::var_os(org_command::OUTPUT_FORMAT_ENV).map(|raw| raw.to_string_lossy().into_owned())
}

/// Normalizes leading `--json` (before a command, shorthand, positional shorthand, or `--help`)
/// alongside shorthands and operator positional rewrites so every downstream helper sees the
/// canonical `[resource, verb, ...]` shape.
fn prepare_args(args: &[String]) -> Cow<'_, [String]> {
    let leading_json = args.first().is_some_and(|a| a == "--json");
    if !leading_json || args.len() == 1 || args.get(1).is_some_and(|a| a == "--json") {
        let expanded = registry::normalize_args(args);
        return match registry::rewrite_positional(&expanded) {
            Some(rewritten) => Cow::Owned(rewritten),
            None => expanded,
        };
    }
    let tail = &args[1..];
    if matches!(tail, [flag] if is_help_flag(flag)) {
        return Cow::Owned(tail.to_vec());
    }
    let expanded = registry::normalize_args(tail);
    let mut effective = match registry::rewrite_positional(&expanded) {
        Some(rewritten) => rewritten,
        None => expanded.into_owned(),
    };
    let table = registry::runtime_table();
    if effective.len() == 2 && !table.verbs(&effective[0]).is_empty() && is_help_flag(&effective[1])
    {
        return Cow::Owned(effective);
    }
    let Some(command) = effective
        .first()
        .zip(effective.get(1))
        .and_then(|(resource, verb)| table.find(resource, verb))
    else {
        return Cow::Borrowed(args);
    };
    if !runtime::help::asks_for_help(command, &effective[2..]) {
        effective.insert(2, "--json".to_owned());
    }
    Cow::Owned(effective)
}

/// Runs the shared `org-command` table against any supplied [`Office`] implementation
/// (either a bound agent socket or a grant-bound person host channel). A shorthand (`who`,
/// `task note`, `context`) is read as its command.
pub fn execute_with_office(program: &str, args: &[String], office: &mut dyn Office) -> Output {
    execute_with_office_and_env(program, args, office, None)
}

/// Like [`execute_with_office`], applying an explicit `AGENT_OS_FORMAT` environment value when
/// neither `--json` nor `--format` is passed on the command line.
pub fn execute_with_office_and_env(
    program: &str,
    args: &[String],
    office: &mut dyn Office,
    env_format: Option<&str>,
) -> Output {
    if matches!(args, [flag] if flag == "--version" || flag == "-V") {
        return Output {
            stdout: format!("{program} {}\n", env!("CARGO_PKG_VERSION")),
            exit_code: 0,
        };
    }
    let effective_args = prepare_args(args);
    let mut sources = runtime::sources::StdSources;
    let mut keys = runtime::keys::UuidV7KeySource;
    let output = registry::run_command_with_env(
        program,
        &effective_args,
        &mut sources,
        &mut keys,
        office,
        env_format,
    );
    registry::augment_help(program, &effective_args, output)
}

/// Runs `agent-os` with the supplied command-line arguments and binding, returning the
/// formatted stdout text and process exit code.
pub fn execute(args: &[String], binding: Binding) -> Output {
    execute_bound(args, &mut auth::office_for(binding), None)
}

/// Runs `agent-os` over `office`; `agent-os --help` opens with the quickstart of the shell's
/// binding state.
fn execute_bound(args: &[String], office: &mut BoundOffice, env_format: Option<&str>) -> Output {
    let mut output = execute_with_office_and_env(
        "agent-os",
        args,
        &mut TransportOffice(&mut *office),
        env_format,
    );
    let top_help = matches!(args, [flag] if is_help_flag(flag))
        || matches!(args, [a, flag] if a == "--json" && is_help_flag(flag));
    if output.exit_code == 0 && top_help {
        output.stdout = format!("{}\n{}", quickstart(office.is_bound()), output.stdout);
    }
    output
}

fn is_help_flag(arg: &str) -> bool {
    arg == "--help" || arg == "-h"
}

/// Recognizes `[--json] session attach ...`, returning `(leading_json, &["session", "attach", ...])`.
fn match_session_attach(args: &[String]) -> Option<(bool, &[String])> {
    match args {
        [flag, a, b, ..] if flag == "--json" && a == "session" && b == "attach" => {
            Some((true, &args[1..]))
        }
        [a, b, ..] if a == "session" && b == "attach" => Some((false, args)),
        _ => None,
    }
}

/// Runs `agent-os`, writing the single envelope or help output to stdout and returning the exit
/// code. `login|whoami|logout|exec` are the external lifecycle; every other command binds
/// through `AGENT_OS_*` environment variables, else the signed-in workspace of the working
/// folder.
pub fn run(args: &[String]) -> u8 {
    if let Some((stdout, exit_code)) = registry::run_lifecycle(args) {
        return emit(&mut io::stdout().lock(), &stdout, exit_code);
    }
    if let Some((leading_json, attach_args)) = match_session_attach(args) {
        return run_session_attach(leading_json, attach_args, auth::env_office());
    }
    let env_fmt = env_format();
    match prepare_msg_watch_stream("agent-os", args, env_fmt.as_deref()) {
        MsgWatchPlan::NotStream => {}
        MsgWatchPlan::Finished(output) => {
            return emit(&mut io::stdout().lock(), &output.stdout, output.exit_code);
        }
        MsgWatchPlan::Stream(opts) => {
            let mut office = auth::env_office();
            auth::notice::onboard(&office, &mut io::stderr().lock());
            return run_msg_watch_stream(&opts, &mut io::stdout().lock(), &mut office);
        }
    }
    let mut office = auth::env_office();
    let effective = prepare_args(args);
    let notices = auth::notice::eligible(registry::runtime_table(), &effective);
    let output = execute_bound(args, &mut office, env_fmt.as_deref());
    if notices && output.exit_code != 2 {
        let mut stderr = io::stderr().lock();
        auth::notice::onboard(&office, &mut stderr);
        auth::notice::unread(&office, &effective, &mut stderr);
    }
    emit(&mut io::stdout().lock(), &output.stdout, output.exit_code)
}

/// Validates a potential continuous `msg watch` command line against the shared `org-command`
/// table without opening any office socket.
pub fn prepare_msg_watch_stream(
    program: &str,
    args: &[String],
    env_format: Option<&str>,
) -> MsgWatchPlan {
    let effective = prepare_args(args);
    registry::prepare_msg_watch_stream(program, &effective, env_format)
}

/// Streams incoming messages as one escaped JSON line per message to `writer`, exiting `0` on
/// `BrokenPipe` and `1` (after one failure envelope) on lease expiry, revoke, logout, or office
/// stop.
pub fn run_msg_watch_stream<W: Write, T: OfficeTransport + ?Sized>(
    opts: &WatchOptions,
    writer: &mut W,
    transport: &mut T,
) -> u8 {
    registry::run_msg_watch_stream(opts, writer, transport)
}

/// Writes `text` and answers the exit code. A reader that closed the pipe
/// (`agent-os ... | head -1`) is not a failure of its own: the command's `exit_code` stands
/// (0 for a success, 1 or 2 for a refusal, so `set -o pipefail` still sees it). Standard
/// output that fails otherwise (a full disk, an I/O error) is 1, which the caller must see.
pub fn emit(out: &mut dyn Write, text: &str, exit_code: u8) -> u8 {
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => exit_code,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => exit_code,
        Err(_) => 1,
    }
}

/// Runs the `session attach` line loop (`doc-28` §2.9) over arbitrary `reader`, `writer`, and
/// `office`: one JSON command per line, one single-line JSON envelope per line. Answers 0 when
/// the input ends or the reader of `writer` goes away (a closed pipe), and 1 when `writer` fails
/// otherwise.
pub fn run_attach_loop<R: BufRead, W: Write>(
    program: &str,
    reader: R,
    writer: W,
    office: &mut dyn Office,
) -> u8 {
    registry::run_attach_loop(program, reader, writer, office)
}

fn run_session_attach(leading_json: bool, args: &[String], mut office: BoundOffice) -> u8 {
    if features::session::wants_help(args) {
        return emit(&mut io::stdout().lock(), SESSION_ATTACH_HELP, 0);
    }
    // A flag is refused before anything binds: exit 2, as every command line that cannot be
    // read is.
    if let Some(refusal) = features::session::usage_refusal(args, leading_json) {
        let line = org_command::failure_envelope_json(&refusal, false);
        return emit(
            &mut io::stdout().lock(),
            &format!("{line}\n"),
            org_command::EXIT_USAGE,
        );
    }
    if let Err(refusal) = office.ensure_connected() {
        // The refusal's own hint says how to get a binding; exit 1 as a one-shot command's
        // refusal does (`doc-96` AX-15). Exit 2 is only for a command line that cannot be read.
        let line = org_command::failure_envelope_json(&refusal, false);
        return emit(&mut io::stdout().lock(), &format!("{line}\n"), 1);
    }
    run_attach_loop(
        "agent-os",
        io::stdin().lock(),
        io::stdout().lock(),
        &mut TransportOffice(office),
    )
}

#[cfg(test)]
mod ax_tests;

#[cfg(test)]
mod tests;
