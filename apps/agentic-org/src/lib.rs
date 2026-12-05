//! `agentic-org`, the operator command line: the composition root of the vertical slices in
//! `features/` (one module per noun, one file per verb), over the shell library
//! `org-cli-shell` (output modes, sanitizing, diagnostics, prompts, configuration and the
//! completion cache) and the host library `org-host`. No agent CLI or office data ownership.
//!
//! Module graph (an arrow points at what a module uses; no slice uses another slice):
//! `lib -> cli, features, error`; `cli -> args, features::*` (their grammars);
//! `features::* -> args, completers, error, host, selection, view`;
//! `args -> completers -> selection -> host`; `completers -> host`; `selection -> error`;
//! `host -> view -> error`.

#![forbid(unsafe_code)]

mod args;
mod cli;
mod completers;
mod error;
mod features;
mod hoist;
mod host;
mod selection;
#[cfg(test)]
mod tests;
mod view;

use std::ffi::OsString;
use std::io::{self, Write};

use clap::error::ErrorKind;
use clap::FromArgMatches;
use org_cli_shell::context::{
    parse_env_format, prescan, resolve_color, resolve_output_format, ExecutionContext, Modes,
    OutputFormat, Prescan, OUTPUT_FORMAT_ENV,
};
use org_cli_shell::error::{render_diagnostic, EXIT_FAILURE};
use org_cli_shell::terminal::{sanitize, Terminal};

use cli::TopCommand;
use error::CliError;
pub(crate) use hoist::hoist_office_words;
use hoist::{
    apply_office_output_format, is_local_agent_value_flag, is_local_repo_value_flag, merge_hoisted,
    scan_local_flags, validate_output_conflict, ExplicitOutput, HoistedFlags,
};

/// The variable a shell's completion script sets to ask for candidates.
const COMPLETE_VAR: &str = "COMPLETE";

/// Runs `agentic-org` with `args` (the program's name first) and answers the exit code. A
/// shell's completion request (`COMPLETE=<shell> agentic-org -- <words>`) is answered first,
/// before any configuration is read and without contacting a host.
pub fn main_entry(args: Vec<OsString>) -> u8 {
    match std::env::var_os(COMPLETE_VAR).filter(|shell| !shell.is_empty() && shell != "0") {
        Some(shell) => complete(&shell, args),
        None => run(args),
    }
}

/// Answers a completion request: the registration script without words, the candidates for
/// the last word otherwise (clap's dynamic completion engine, over the cache the completers
/// read). Written fallibly: a closed standard output is not a failure.
fn complete(shell: &std::ffi::OsStr, mut args: Vec<OsString>) -> u8 {
    let shells = clap_complete::env::Shells::builtins();
    let name = std::path::Path::new(shell)
        .file_stem()
        .unwrap_or(shell)
        .to_string_lossy()
        .into_owned();
    let Some(completer) = shells.completer(&name) else {
        let _ = writeln!(
            io::stderr(),
            "agentic-org: completion: unknown shell `{}`",
            sanitize(&name)
        );
        return EXIT_FAILURE;
    };
    let words = args
        .iter()
        .position(|arg| arg == "--")
        .map_or(args.len(), |at| at + 1);
    let mut buf = Vec::new();
    let written = if words >= args.len() {
        completer.write_registration(
            COMPLETE_VAR,
            "agentic-org",
            "agentic-org",
            "agentic-org",
            &mut buf,
        )
    } else {
        let current = std::env::current_dir().ok();
        let mut command = cli::command();
        command.build();
        completer.write_complete(
            &mut command,
            args.split_off(words),
            current.as_deref(),
            &mut buf,
        )
    };
    if let Err(error) = written {
        let _ = writeln!(
            io::stderr(),
            "agentic-org: completion: {}",
            sanitize(&error.to_string())
        );
        return EXIT_FAILURE;
    }
    match org_cli_shell::terminal::write_out(&mut io::stdout(), &buf) {
        Ok(()) => 0,
        Err(error) => org_cli_shell::error::CliDiagnostic::exit_code(&error),
    }
}

/// `agentic-org help [<command>...]` is `agentic-org [<command>...] --help`.
fn help_routing(mut args: Vec<OsString>) -> Vec<OsString> {
    if args.get(1).is_some_and(|word| word == "help") {
        args.remove(1);
        args.push("--help".into());
    }
    args
}

/// Runs a command line that is not a completion request.
pub fn run(args: Vec<OsString>) -> u8 {
    let args = help_routing(args);
    let pre = prescan(&args);
    let mut command = cli::command();
    let parsed = command
        .try_get_matches_from_mut(args)
        .and_then(|matches| cli::Cli::from_arg_matches(&matches));
    let cli = match parsed {
        Ok(cli) => cli,
        Err(error) => return clap_answer(&error, &pre),
    };
    let explicit = ExplicitOutput {
        json: cli.global.json,
        quiet: cli.global.quiet,
        format: cli.global.format.map(args::FormatArg::into_shell),
        table_format: false,
        table_format_kind: None,
        dry_run: cli.global.dry_run,
    };
    let mut modes = cli.modes();
    let Some(mut top) = cli.command else {
        // `agentic-org` alone: its help, colored as standard output is (`--color always`).
        modes.ignore_env_format = true;
        let mut ctx = ExecutionContext::detect(modes);
        org_cli_shell::prompt::sync_colors(&ctx);
        let help = cli::command().render_help();
        let text = if ctx.stdout_color() {
            help.ansi().to_string()
        } else {
            help.to_string()
        };
        return write_or_closed(&mut ctx, &text);
    };
    let mut remote_server = cli.global.server;
    let mut remote_pin = cli.global.tls_pin;
    if let TopCommand::SignIn(args) = &mut top {
        if let Err(error) = args.merge_remote_options(remote_server.take(), remote_pin.take()) {
            return ExecutionContext::detect(modes).report(&error);
        }
    } else if (remote_server.is_some() || remote_pin.is_some()) && top.office_resource().is_none() {
        return ExecutionContext::detect(modes).report(&CliError::usage(
            "--server and --tls-pin are valid only for remote sign-in and office commands",
        ));
    }
    let (top, explicit, passthrough_meta) = match prepare_modes(top, explicit, &mut modes) {
        Ok(prepared) => prepared,
        Err(error) => {
            let mut ctx = ExecutionContext::detect(modes);
            return ctx.report(&error);
        }
    };
    if !passthrough_meta && !explicit.has_output_override() {
        if let Err(bad) = parse_env_format(&|name| std::env::var_os(name)) {
            let mut ctx = ExecutionContext::detect(modes);
            let error = CliError::usage(format!(
                "{OUTPUT_FORMAT_ENV} must be json, compact, yaml, tsv or table, not `{}`",
                sanitize(&bad)
            ))
            .with_help("Unset AGENT_OS_FORMAT or override with --format, --json, or -q.");
            return ctx.report(&error);
        }
    }
    let mut ctx = ExecutionContext::detect(modes);
    org_cli_shell::prompt::sync_colors(&ctx);
    // Ctrl+C restores the cursor and exits 130. Not for `serve`, which blocks its stop
    // signals itself, nor while the host may read a password or a recovery code: that
    // prompt blocks the signals on its own thread to restore the terminal first, and a
    // handler thread would end the process with echo off.
    if !matches!(
        top,
        TopCommand::Serve(_) | TopCommand::Domain(_) | TopCommand::Setup(_)
    ) && !top.reads_a_secret()
    {
        org_cli_shell::terminal::install_interrupt_handler();
    }
    match dispatch(
        top,
        &explicit,
        passthrough_meta,
        &mut ctx,
        remote_server,
        remote_pin,
    ) {
        Ok(()) => 0,
        Err(error) => ctx.report(&error),
    }
}

fn write_or_closed(ctx: &mut ExecutionContext, text: &str) -> u8 {
    match ctx.out(text) {
        Ok(()) => 0,
        Err(error) => ctx.report(&CliError::from(error)),
    }
}

/// Help, the version, or a command line clap refused: help and the version on standard
/// output; a refusal as a JSON envelope on standard error under `--json` (or `AGENT_OS_FORMAT=json`
/// / agent-harness PTY), or clap's own message (sanitized) otherwise; exit 2.
fn clap_answer(error: &clap::Error, pre: &Prescan) -> u8 {
    let modes = Modes {
        json: pre.json,
        quiet: pre.quiet,
        format: pre.format,
        color: pre.color.unwrap_or_default(),
        no_color: pre.no_color,
        ..Modes::default()
    };
    let terminal = Terminal::detect();
    let env = |name: &str| std::env::var_os(name);
    if matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        let mut help_modes = modes;
        help_modes.ignore_env_format = true;
        let styled = error.render();
        let text = if resolve_color(&help_modes, terminal.stdout_tty, &env) {
            styled.ansi().to_string()
        } else {
            styled.to_string()
        };
        let mut ctx = ExecutionContext::detect(help_modes);
        return write_or_closed(&mut ctx, &text);
    }
    let rendered = error.render().to_string();
    let mut err = io::stderr();
    let json_errors = pre.json
        || (!pre.quiet && resolve_output_format(&modes, &terminal, &env) == OutputFormat::Json);
    if json_errors {
        let mut lines = rendered.lines().filter(|line| !line.trim().is_empty());
        let (message, help) = if error.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        {
            (
                "a subcommand is required".to_owned(),
                rendered.trim_end().to_owned(),
            )
        } else {
            let message = lines
                .next()
                .unwrap_or("the command line could not be read")
                .trim_start_matches("error: ")
                .to_owned();
            (message, lines.collect::<Vec<_>>().join("\n"))
        };
        let usage = CliError::usage(message).with_help(help);
        render_diagnostic(&usage, true, terminal.stderr_tty, false, &mut err);
    } else {
        let text: Vec<String> = rendered
            .lines()
            .map(|line| sanitize(line).into_owned())
            .collect();
        let _ = writeln!(err, "{}", text.join("\n").trim_end());
    }
    u8::try_from(error.exit_code()).unwrap_or(EXIT_FAILURE)
}

/// `serve`, `setup` and `recovery` report in prose and have no preview; `sign-in` signs in
/// and saves its context: an explicit global flag they cannot honour is refused, never ignored.
fn refuse_unsupported_modes(top: &TopCommand, explicit: &ExplicitOutput) -> Result<(), CliError> {
    let (name, refused): (&str, &[(&str, bool)]) = match top {
        TopCommand::Serve(_) => (
            "serve",
            &[
                ("--json", explicit.json),
                ("--quiet", explicit.quiet),
                ("--format", explicit.format.is_some()),
                ("--dry-run", explicit.dry_run),
            ],
        ),
        TopCommand::Setup(_) => (
            "setup",
            &[
                ("--json", explicit.json),
                ("--quiet", explicit.quiet),
                ("--format", explicit.format.is_some()),
                ("--dry-run", explicit.dry_run),
            ],
        ),
        TopCommand::Recovery(_) => (
            "recovery",
            &[
                ("--json", explicit.json),
                ("--quiet", explicit.quiet),
                ("--format", explicit.format.is_some()),
                ("--dry-run", explicit.dry_run),
            ],
        ),
        TopCommand::SignIn(_) => ("sign-in", &[("--dry-run", explicit.dry_run)]),
        _ => return Ok(()),
    };
    match refused.iter().find(|(_, given)| *given) {
        Some((flag, _)) => Err(CliError::usage(format!("`{name}` does not take {flag}"))
            .with_help(format!("agentic-org {name} --help"))),
        None => Ok(()),
    }
}

/// Whether `TopCommand::Agent(pass)` names one of the operator-local clap verbs
/// (`agent bind|export|import|renew|sessions`) rather than an office command table verb.
fn is_local_agent_verb(args: &[String]) -> bool {
    matches!(
        args.first().map(String::as_str),
        Some("bind" | "export" | "import" | "renew" | "sessions")
    )
}

/// Whether `sign-in -- <command...>` targets one of the operator-local clap verbs
/// (`agent bind|export|import|renew|sessions`).
fn is_sign_in_local_agent(command: &[String]) -> bool {
    command.first().map(String::as_str) == Some("agent") && is_local_agent_verb(&command[1..])
}

/// Whether `sign-in -- <command...>` targets one of the operator-local `repo` credential verbs
/// (`repo set-credential|credential-status|revoke-credential`).
fn is_sign_in_local_repo(command: &[String]) -> bool {
    command.first().map(String::as_str) == Some("repo")
        && features::repo::is_local_verb(&command[1..])
}

/// Whether `top` is a passthrough host command (`serve`, `setup`, `recovery`) whose
/// arguments include `-h` or `--help` before `--`.
fn is_passthrough_host_help(top: &TopCommand) -> bool {
    let args = match top {
        TopCommand::Serve(p) | TopCommand::Recovery(p) => &p.args,
        TopCommand::Setup(p) => &p.args,
        _ => return false,
    };
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
}

fn hoist_sign_in_words(args: &mut features::sign_in::SignInArgs) -> Result<HoistedFlags, CliError> {
    if is_sign_in_local_agent(args.command()) {
        return Ok(scan_local_flags(
            &args.command()[1..],
            is_local_agent_value_flag,
        ));
    }
    if is_sign_in_local_repo(args.command()) {
        return Ok(scan_local_flags(
            &args.command()[1..],
            is_local_repo_value_flag,
        ));
    }
    let (cleaned, hoisted) = hoist_office_words(args.command())?;
    *args.command_mut() = cleaned;
    Ok(hoisted)
}

fn hoist_command_flags(top: &mut TopCommand) -> Result<Option<HoistedFlags>, CliError> {
    if let TopCommand::Agent(pass) = top {
        if is_local_agent_verb(&pass.args) {
            return Ok(Some(scan_local_flags(
                &pass.args,
                is_local_agent_value_flag,
            )));
        }
    }
    if let TopCommand::Repo(pass) = top {
        if features::repo::is_local_verb(&pass.args) {
            return Ok(Some(scan_local_flags(&pass.args, is_local_repo_value_flag)));
        }
    }
    if let Some((resource, pass_args)) = top.office_resource_mut() {
        let mut full = Vec::with_capacity(pass_args.len() + 1);
        full.push(resource.to_owned());
        full.extend(pass_args.iter().cloned());
        let (cleaned, hoisted) = hoist_office_words(&full)?;
        *pass_args = cleaned.into_iter().skip(1).collect();
        return Ok(Some(hoisted));
    }
    if let TopCommand::Org(args) = top {
        if let Some(words) = args.office_words() {
            let (_, hoisted) = hoist_office_words(&words)?;
            return Ok(Some(hoisted));
        }
    }
    if let TopCommand::SignIn(args) = top {
        if !args.command().is_empty() {
            return Ok(Some(hoist_sign_in_words(args)?));
        }
    }
    Ok(None)
}

fn prepare_modes(
    mut top: TopCommand,
    mut explicit: ExplicitOutput,
    modes: &mut Modes,
) -> Result<(TopCommand, ExplicitOutput, bool), CliError> {
    if let Some(hoisted) = hoist_command_flags(&mut top)? {
        let passthrough = merge_hoisted(hoisted, &mut explicit, modes)?;
        return Ok((top, explicit, passthrough));
    }
    let passthrough = is_passthrough_host_help(&top);
    validate_output_conflict(&explicit)?;
    if passthrough || explicit.has_output_override() {
        modes.ignore_env_format = true;
    }
    Ok((top, explicit, passthrough))
}

fn dispatch(
    top: TopCommand,
    explicit: &ExplicitOutput,
    passthrough_meta: bool,
    ctx: &mut ExecutionContext,
    server: Option<String>,
    tls_pin: Option<String>,
) -> Result<(), CliError> {
    use features::*;
    refuse_unsupported_modes(&top, explicit)?;
    if server.is_none() && tls_pin.is_none() {
        if let TopCommand::Agent(pass) = &top {
            if let Some(outcome) = agent::try_run(&pass.args, ctx) {
                return outcome;
            }
        }
        if let TopCommand::Repo(pass) = &top {
            if let Some(outcome) = repo::try_run(&pass.args, ctx) {
                return outcome;
            }
        }
    }
    if let Some((resource, words)) = top.office_resource() {
        let words: Vec<String> = std::iter::once(resource.to_owned())
            .chain(words.iter().cloned())
            .collect();
        let words = apply_office_output_format(words, explicit, passthrough_meta, ctx);
        return sign_in::office_proxy::run_with_server(words, ctx, server, tls_pin);
    }
    match top {
        TopCommand::Serve(pass) => serve::run(pass.args, ctx),
        TopCommand::Setup(pass) => setup::run(&pass.args, ctx),
        TopCommand::SignIn(mut args) => {
            if args.server.is_some() {
                return sign_in::run(args, ctx);
            }
            if let Some(outcome) = agent::try_run_after_sign_in(
                args.instance_name(),
                args.office_id(),
                args.command(),
                ctx,
            ) {
                return outcome;
            }
            if let Some(outcome) = repo::try_run_after_sign_in(
                args.instance_name(),
                args.office_id(),
                args.command(),
                ctx,
            ) {
                return outcome;
            }
            if !args.command().is_empty() {
                let words = std::mem::take(args.command_mut());
                *args.command_mut() =
                    apply_office_output_format(words, explicit, passthrough_meta, ctx);
            }
            sign_in::run(args, ctx)
        }
        TopCommand::Logout => sign_in::remote::logout(ctx),
        TopCommand::Context(args) => context::run(args, ctx),
        TopCommand::Admin(args) => admin::run(args, ctx),
        TopCommand::Domain(args) => domain::run(args, ctx),
        TopCommand::Org(args) => match args.office_words() {
            Some(words) => {
                let (cleaned, _) = hoist_office_words(&words)?;
                let cleaned = apply_office_output_format(cleaned, explicit, passthrough_meta, ctx);
                sign_in::office_proxy::run(cleaned, ctx)
            }
            None => org::run(args, ctx),
        },
        TopCommand::Office(args) => office::run(args, ctx),
        TopCommand::Project(args) => project::run(args, ctx),
        TopCommand::Provider(args) => provider::run(args, ctx),
        TopCommand::Github(args) => github::run(args, ctx),
        TopCommand::Release(args) => release::run(args, ctx),
        TopCommand::Service(args) => service::run(args, ctx),
        TopCommand::Instance(args) => instance::run(args, ctx),
        TopCommand::Backup(args) => backup::backup(args, ctx),
        TopCommand::Restore(args) => backup::restore(args, ctx),
        TopCommand::Recovery(pass) => recovery::run(pass.args, ctx),
        TopCommand::Status(args) => status::run(args, ctx),
        TopCommand::Logs(args) => diagnostics::logs(args, ctx),
        TopCommand::Doctor(args) => diagnostics::doctor(args, ctx),
        TopCommand::Support(args) => diagnostics::support(args, ctx),
        TopCommand::Uninstall(args) => diagnostics::uninstall(args, ctx),
        TopCommand::Completion(args) => completion::run(args, cli::command(), ctx),
        _ => Err(CliError::usage("this command runs over the office channel")),
    }
}
