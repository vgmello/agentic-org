//! `agentic-org setup`: set up this computer's instance and register its service.

mod local_domain;
mod run;
#[cfg(test)]
mod tests;

use std::ffi::{OsStr, OsString};

use clap::Args;
use clap_complete::engine::{ArgValueCompleter, CompletionCandidate};
use org_cli_shell::context::ExecutionContext;
use org_cli_shell::error::ShellError;

pub(crate) use run::HELP;

use crate::error::CliError;
use crate::host::ReportOut;

/// Setup's own flags for dynamic `<TAB>` completion while preserving its tested passthrough
/// refusal order (refused globals, satellite flags, `--help`, root refusal, then options).
/// `--no-input` is omitted here because `GlobalArgs` already supplies it to `clap_complete`.
const SETUP_FLAGS: [(&str, &str); 16] = [
    ("--name", "Instance name (default: \"default\")"),
    ("--port", "Local HTTP loopback port (1..65535)"),
    (
        "--local-domain",
        "Enable https://[name.]agentic-org.internal without prompting",
    ),
    (
        "--no-local-domain",
        "Skip local HTTPS domain and stay on loopback HTTP",
    ),
    (
        "--no-open",
        "Do not open the active HQ URL in your default browser",
    ),
    (
        "--remote",
        "Expose authenticated HTTPS on 0.0.0.0:7420 (shortcut for --bind)",
    ),
    ("--bind", "Expose authenticated HTTPS on <IP:port>"),
    ("--origin", "Public HTTPS origin URL for remote bind"),
    ("--tls-cert", "TLS certificate PEM path for remote bind"),
    ("--tls-key", "TLS private key PEM path for remote bind"),
    (
        "--accept-satellites",
        "Accept remote satellite offices over mTLS on 0.0.0.0:7443",
    ),
    ("--federation-bind", "mTLS federation listen <IP:port>"),
    (
        "--federation-advertise",
        "Comma-separated DNS/IP SANs for HQ federation cert",
    ),
    (
        "--non-interactive",
        "Run headless setup from --config <file>",
    ),
    (
        "--config",
        "Strict JSON config file for --non-interactive setup",
    ),
    ("--help", "Show setup help"),
];

const VALUE_TAKING_FLAGS: [&str; 8] = [
    "--port",
    "--bind",
    "--origin",
    "--tls-cert",
    "--tls-key",
    "--config",
    "--federation-bind",
    "--federation-advertise",
];

/// Passthrough arguments for `agentic-org setup` with dynamic `<TAB>` flag and `--name` completion.
#[derive(Args, Debug, Clone, Default)]
pub(crate) struct SetupPassArgs {
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        num_args = 0..,
        value_name = "ARGS",
        add = ArgValueCompleter::new(complete_setup_args)
    )]
    pub(crate) args: Vec<String>,
}

fn complete_setup_args(current: &OsStr) -> Vec<CompletionCandidate> {
    let args: Vec<OsString> = std::env::args_os().collect();
    let typed = match args.iter().position(|arg| arg == "--") {
        Some(at) => &args[at + 1..],
        None => &args[..],
    };
    let cursor_index = std::env::var("_CLAP_COMPLETE_INDEX")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    complete_setup_words(typed, cursor_index, current, crate::completers::instances)
}

pub(super) fn complete_setup_words(
    typed: &[OsString],
    cursor_index: Option<usize>,
    current: &OsStr,
    complete_instances: impl FnOnce(&OsStr) -> Vec<CompletionCandidate>,
) -> Vec<CompletionCandidate> {
    // `zsh`/`bash`/`elvish` pass `_CLAP_COMPLETE_INDEX` (and `zsh` omits the trailing empty token
    // from `argv`); `fish` omits `_CLAP_COMPLETE_INDEX` and appends the current token at the end.
    let index = cursor_index.unwrap_or_else(|| typed.len().saturating_sub(1));
    let previous = index
        .checked_sub(1)
        .and_then(|idx| typed.get(idx))
        .and_then(|word| word.to_str());
    if previous == Some("--name") {
        return complete_instances(current);
    }
    if previous.is_some_and(|flag| VALUE_TAKING_FLAGS.contains(&flag)) {
        return Vec::new();
    }
    let prefix = current.to_string_lossy();
    SETUP_FLAGS
        .iter()
        .filter(|(flag, _)| flag.starts_with(prefix.as_ref()))
        .map(|(flag, help)| CompletionCandidate::new(*flag).help(Some((*help).into())))
        .collect()
}

/// `agentic-org setup ...`: its words reach its own parser as written (the order of its
/// refusals is a tested contract). Its report is the command's output, on standard output.
pub(crate) fn run(arguments: &[String], ctx: &mut ExecutionContext) -> Result<(), CliError> {
    let mut out = ReportOut::new(std::io::stdout());
    match run::run(
        arguments,
        may_ask(ctx, arguments),
        ctx.stderr_color(),
        &mut out,
    )? {
        run::SetUp::Help => Ok(ctx.out(&format!("{HELP}\n"))?),
        run::SetUp::Done if out.closed() => Err(ShellError::OutputClosed.into()),
        run::SetUp::Done => Ok(()),
    }
}

/// Whether setup may ask for its port: someone can be asked
/// ([`ExecutionContext::can_prompt`]: standard input and standard error are terminals, and
/// neither `--no-input` nor `AGENTIC_ORG_NO_INPUT=1` is on), and `--no-input` is not written
/// among setup's own words either.
fn may_ask(ctx: &ExecutionContext, arguments: &[String]) -> bool {
    ctx.can_prompt() && !arguments.iter().any(|arg| arg == run::NO_INPUT)
}

/// A command line setup cannot use is exit 2 with setup's help named; cancellation is exit
/// 130 (`ShellError::Cancelled`); a refusal or failure is the host's (exit 1).
impl From<run::SetupError> for CliError {
    fn from(error: run::SetupError) -> Self {
        match error {
            run::SetupError::Usage(message) => {
                CliError::usage(message).with_help("agentic-org setup --help")
            }
            run::SetupError::Cancelled => CliError::from(ShellError::Cancelled),
            run::SetupError::Failed(message) => CliError::from(message),
        }
    }
}
