//! `agentic-org setup [--name <instance>] [--port <port>]`: composes the platform adapters and
//! runs [`org_host_setup`]. Satellite flags are refused before anything else.
//!
//! `agentic-org setup --non-interactive --config <file> [--name <instance>]` takes the whole
//! setup input from a strict JSON file ([`org_host_setup::configuration`] documents it), asks
//! nothing, fetches nothing and prints no link. With `"service": "foreground"` in the file
//! nothing is registered or started: `agentic-org serve --setup <file>` runs that setup
//! when the instance is not set up yet and then serves it (`crate::host::configured`).
//!
//! Its own argument grammar is kept as it is: the order of its refusals (satellite flags,
//! then root, then the options) is a tested contract.

use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Write};

use org_cli_shell::terminal::sanitize;
use org_host_setup::Request;

use crate::host;

pub(crate) const HELP: &str = "Set up this computer's instance and register its service:\n  \
agentic-org setup [--name <instance>] [--port <port>] [--remote | --bind <IP:port>] [--origin <https://...>] [--tls-cert <path> --tls-key <path>] [--accept-satellites | --federation-bind <IP:port>] [--federation-advertise <host,...>] [--local-domain | --no-local-domain] [--no-open]\n\
Use when: initializing a new Agentic Org instance on this computer, registering its OS background service, exposing remote authenticated HTTPS (--remote / --bind), or enabling HQ mTLS federation for remote satellites (--accept-satellites / --federation-bind).\n\
Without --name the instance is \"default\" on port 7420; a named instance takes the first free port from 7421.\n\
Interactive setup asks whether to enable https://agentic-org.internal (or https://<name>.agentic-org.internal for named instances) or stay on loopback HTTP, and opens the active URL in your default browser; pass --local-domain to enable without asking, --no-local-domain to stay on loopback HTTP, or --no-open to skip opening the browser.\n\
Pass --remote (shortcut for --bind 0.0.0.0:7420) or --bind <IP:port> to expose the browser UI and API over authenticated HTTPS (optional --origin and paired --tls-cert / --tls-key; skips local .internal domain).\n\
Pass --accept-satellites (shortcut for --federation-bind 0.0.0.0:7443) or --federation-bind <IP:port> to accept remote satellite offices over mTLS;\n\
--federation-advertise adds comma-separated DNS/IP SANs (hostnames or IPs without ports) to HQ's federation cert.\n\
Without a terminal, from a file (service mode, data folder, credential directory, \
address, optional federation):\n  agentic-org setup --non-interactive --config <file> [--name <instance>]\n\
Use when: automating headless, CI, or container instance setup from a strict JSON config file.";

/// What a `setup` run did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SetUp {
    /// `--help`: the caller prints [`HELP`].
    Help,
    /// Setup ran; its report went to `out`.
    Done,
}

/// Why setup did not run.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SetupError {
    /// A command line setup cannot use: an unknown or repeated flag, a flag without its
    /// value, a value out of range, flags that do not go together. Exit 2.
    Usage(String),
    /// A refusal or a failure: who runs it, the configuration file, the platform. Exit 1.
    Failed(String),
}

/// A host operation's refusal or failure.
impl From<String> for SetupError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

fn usage(message: impl Into<String>) -> SetupError {
    SetupError::Usage(message.into())
}

/// The global flags setup cannot honour (it reports in prose and has no preview), written
/// among its own words where the global parser does not see them: refused, never ignored.
const REFUSED_GLOBALS: [(&str, &str); 5] = [
    ("--json", "--json"),
    ("-q", "--quiet"),
    ("--quiet", "--quiet"),
    ("--format", "--format"),
    ("--dry-run", "--dry-run"),
];

/// `--no-input` written among setup's own words: honoured as the global flag is.
pub(super) const NO_INPUT: &str = "--no-input";

/// Opt into `https://[name.]agentic-org.internal` without showing the interactive domain wizard.
const LOCAL_DOMAIN: &str = "--local-domain";

/// Opt out of `https://[name.]agentic-org.internal` and stay on loopback HTTP.
const NO_LOCAL_DOMAIN: &str = "--no-local-domain";

/// Opt out of automatically opening the active HQ URL in the OS default browser after setup.
const NO_OPEN: &str = "--no-open";

/// Shortcut for `--bind 0.0.0.0:7420` (authenticated HTTPS browser UI & API on all interfaces).
const REMOTE: &str = "--remote";

/// Shortcut for `--federation-bind 0.0.0.0:7443` (accept remote satellite offices over mTLS).
const ACCEPT_SATELLITES: &str = "--accept-satellites";

const DEFAULT_REMOTE_BIND: &str = "0.0.0.0:7420";
const DEFAULT_SATELLITE_BIND: &str = "0.0.0.0:7443";

#[derive(Clone, Copy, Default)]
struct SetupBoolFlags {
    non_interactive: bool,
    local_domain: bool,
    no_local_domain: bool,
    no_open: bool,
    remote: bool,
    accept_satellites: bool,
}

pub(crate) fn run(
    arguments: &[String],
    can_prompt: bool,
    color_stderr: bool,
    out: &mut dyn Write,
) -> Result<SetUp, SetupError> {
    run_as_with_color(
        arguments,
        org_host::Config::refuse_root,
        can_prompt,
        color_stderr,
        out,
    )
}

/// Returns the canonical flag name if any argument is a global flag `setup` refuses.
fn refused_global(arguments: &[String]) -> Option<&'static str> {
    REFUSED_GLOBALS
        .iter()
        .find(|(word, _)| {
            arguments
                .iter()
                .any(|arg| arg == word || (*word == "--format" && arg.starts_with("--format=")))
        })
        .map(|(_, flag)| *flag)
}

fn has_satellite_flag(arguments: &[String]) -> bool {
    arguments.iter().any(|arg| {
        matches!(arg.as_str(), "--hq" | "--satellite" | "--invitation")
            || arg.starts_with("--hq=")
            || arg.starts_with("--invitation=")
    })
}

fn is_help_request(arguments: &[String]) -> bool {
    matches!(arguments, [flag] if flag == "--help" || flag == "-h")
}

fn run_non_interactive(
    options: &BTreeMap<String, String>,
    flags: SetupBoolFlags,
    file: &str,
    out: &mut dyn Write,
) -> Result<SetUp, SetupError> {
    if options.contains_key("--port")
        || flags.remote
        || options.contains_key("--bind")
        || options.contains_key("--origin")
        || options.contains_key("--tls-cert")
        || options.contains_key("--tls-key")
    {
        return Err(usage(
            "--port, --remote, --bind, --origin, --tls-cert, and --tls-key are not used with \
             --config: the address is in the file",
        ));
    }
    if flags.local_domain || flags.no_local_domain || flags.no_open {
        return Err(usage(
            "--local-domain, --no-local-domain, and --no-open are not used with --config: \
             non-interactive setup never enables the local domain or opens a browser",
        ));
    }
    if flags.accept_satellites
        || options.contains_key("--federation-bind")
        || options.contains_key("--federation-advertise")
    {
        return Err(usage(
            "--accept-satellites, --federation-bind, and --federation-advertise are not used \
             with --config: set \"federation\" in the file",
        ));
    }
    host::configured(
        std::path::Path::new(file),
        options.get("--name").map(String::as_str),
        out,
    )
    .map(|()| SetUp::Done)
    .map_err(SetupError::Failed)
}

fn try_non_interactive(
    flags: SetupBoolFlags,
    options: &BTreeMap<String, String>,
    out: &mut dyn Write,
) -> Result<Option<SetUp>, SetupError> {
    match (flags.non_interactive, options.get("--config")) {
        (true, Some(file)) => run_non_interactive(options, flags, file, out).map(Some),
        (true, None) => Err(usage("--non-interactive needs --config <file>")),
        (false, Some(_)) => Err(usage("--config is read only with --non-interactive")),
        (false, None) => Ok(None),
    }
}

/// [`run`], with the check of who may own an instance and its service given by the caller
/// (the composition passes the host's root refusal; a test passes its own). `can_prompt`
/// says whether someone may be asked for the port or local domain (the run's `can_prompt`, with
/// `--no-input` among setup's words honoured).
#[cfg(test)]
pub(super) fn run_as(
    arguments: &[String],
    may_run_the_service: impl FnOnce() -> Result<(), String>,
    can_prompt: bool,
    out: &mut dyn Write,
) -> Result<SetUp, SetupError> {
    run_as_with_color(arguments, may_run_the_service, can_prompt, false, out)
}

fn run_as_with_color(
    arguments: &[String],
    may_run_the_service: impl FnOnce() -> Result<(), String>,
    can_prompt: bool,
    color_stderr: bool,
    out: &mut dyn Write,
) -> Result<SetUp, SetupError> {
    if let Some(flag) = refused_global(arguments) {
        return Err(usage(format!("`setup` does not take {flag}")));
    }
    // Never write a fake HQ or enroll a satellite from here.
    if has_satellite_flag(arguments) {
        return Err(usage(
            "setup creates HQ only; use HQ's Add office flow for satellites",
        ));
    }
    if is_help_request(arguments) {
        return Ok(SetUp::Help);
    }
    // Setup reserves the instance, makes its custody and registers a service that runs as
    // the user who ran it, and the service refuses root (ADR-0017 decision 10). So root is
    // refused here, before anything is read or made, with the service's own words. Nothing
    // above reads more than the arguments. (`admin reset` run by root for the service user
    // is another command and is not judged here.)
    may_run_the_service()?;
    let flags = SetupBoolFlags {
        non_interactive: arguments.iter().any(|arg| arg == "--non-interactive"),
        local_domain: arguments.iter().any(|arg| arg == LOCAL_DOMAIN),
        no_local_domain: arguments.iter().any(|arg| arg == NO_LOCAL_DOMAIN),
        no_open: arguments.iter().any(|arg| arg == NO_OPEN),
        remote: arguments.iter().any(|arg| arg == REMOTE),
        accept_satellites: arguments.iter().any(|arg| arg == ACCEPT_SATELLITES),
    };
    let arguments: Vec<String> = arguments
        .iter()
        .filter(|arg| {
            !matches!(
                arg.as_str(),
                "--non-interactive"
                    | NO_INPUT
                    | LOCAL_DOMAIN
                    | NO_LOCAL_DOMAIN
                    | NO_OPEN
                    | REMOTE
                    | ACCEPT_SATELLITES
            )
        })
        .cloned()
        .collect();
    let options = crate::host::options(
        &arguments,
        &[
            "--name",
            "--port",
            "--bind",
            "--origin",
            "--tls-cert",
            "--tls-key",
            "--config",
            "--federation-bind",
            "--federation-advertise",
        ],
    )
    .map_err(SetupError::Usage)?;
    if let Some(done) = try_non_interactive(flags, &options, out)? {
        return Ok(done);
    }
    if flags.local_domain && flags.no_local_domain {
        return Err(usage(
            "--local-domain and --no-local-domain cannot be used together",
        ));
    }
    if flags.local_domain && (flags.remote || options.contains_key("--bind")) {
        return Err(usage(
            "--local-domain is not used with --remote or --bind: remote HTTPS binds directly on \
             the configured address",
        ));
    }
    let port = options
        .get("--port")
        .map(|p| {
            p.parse::<u16>().ok().filter(|p| *p != 0).ok_or_else(|| {
                usage(format!(
                    "--port must be a number from 1 to 65535, not {p:?}"
                ))
            })
        })
        .transpose()?;
    let remote_bind = parse_remote_bind_flags(flags.remote, port.is_some(), &options)
        .map_err(SetupError::Usage)?;
    let federation = parse_federation_flags(
        flags.accept_satellites,
        options.get("--federation-bind").map(String::as_str),
        options.get("--federation-advertise").map(String::as_str),
    )
    .map_err(SetupError::Usage)?;
    let platform = host::platform(false)?;
    let program = host::own_program()?;
    let mut ask = ask_port;
    let terminal = std::io::stdout().is_terminal();
    let instance_name = options.get("--name").cloned();
    let is_remote_bind = remote_bind.is_some();
    let request = Request {
        name: instance_name.clone(),
        port,
        // Only when someone can be asked: never under `--no-input` or
        // `AGENTIC_ORG_NO_INPUT=1`, even on a terminal (the default port is taken).
        prompt: if can_prompt && !is_remote_bind {
            Some(&mut ask)
        } else {
            None
        },
        named_port_base: host::named_port_base()?,
        program,
        env: host::service_environment()?,
        terminal,
        development_keys: host::development_keys()?,
        configuration: None,
        remote_bind,
        federation,
    };
    org_host_setup::run(&platform, request, out).map_err(SetupError::Failed)?;
    let initial_status = org_host_setup::domain_status(instance_name.as_deref(), None).ok();
    let active_origin = initial_status
        .as_ref()
        .map(|v| v.active_origin.as_str())
        .filter(|u| !u.is_empty())
        .map(str::to_owned);
    let active_is_remote_https = is_remote_bind
        || active_origin
            .as_deref()
            .is_some_and(|u| !is_local_loopback_or_internal_origin(u));
    let mut open_url: Option<String> = active_origin.clone();
    let domain_action = resolve_local_domain_action(
        can_prompt,
        flags.local_domain,
        flags.no_local_domain,
        active_is_remote_https,
    );
    if domain_action != LocalDomainAction::Skip {
        let loopback_origin = active_origin
            .as_deref()
            .filter(|u| u.starts_with("http://"))
            .unwrap_or("http://127.0.0.1:7420");
        let mut stderr = std::io::stderr();
        if let Some(enabled_origin) = run_local_domain_step_with(
            DomainStepTarget {
                instance_name: instance_name.as_deref(),
                action: domain_action,
                loopback_origin,
            },
            initial_status,
            |domain_origin, fallback_origin| {
                ask_local_domain_choice(color_stderr, domain_origin, fallback_origin)
            },
            || org_host_setup::domain_enable(instance_name.as_deref(), None),
            out,
            &mut stderr,
        ) {
            open_url = Some(enabled_origin);
        }
    } else if flags.local_domain && active_is_remote_https {
        let _ = writeln!(
            out,
            "Local domain: skipped (instance is configured for remote HTTPS)."
        );
    }
    if should_auto_open_browser(
        can_prompt && terminal,
        flags.no_open || active_is_remote_https,
        org_host_setup::can_open_browser(),
    ) {
        if let Some(url) = open_url.filter(|u| is_local_loopback_or_internal_origin(u)) {
            try_open_browser_with(&url, org_host_setup::open_browser_url, out);
        }
    }
    Ok(SetUp::Done)
}

pub(super) fn is_local_loopback_or_internal_origin(origin: &str) -> bool {
    origin.starts_with("http://127.0.0.1:")
        || origin.starts_with("http://[::1]:")
        || origin == "https://agentic-org.internal"
        || (origin.starts_with("https://") && origin.ends_with(".agentic-org.internal"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalDomainAction {
    /// Ask interactively on stderr between `https://<domain>` (default) and loopback HTTP.
    Prompt,
    /// Enable `https://<domain>` directly without asking (`--local-domain`).
    Enable,
    /// Stay on loopback HTTP (`--no-local-domain`, remote HTTPS, or non-interactive).
    Skip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WizardChoice {
    EnableLocalDomain,
    UseLoopback,
    Cancelled,
}

pub(super) struct DomainStepTarget<'a> {
    pub(super) instance_name: Option<&'a str>,
    pub(super) action: LocalDomainAction,
    pub(super) loopback_origin: &'a str,
}

pub(super) fn resolve_local_domain_action(
    can_prompt: bool,
    local_domain: bool,
    no_local_domain: bool,
    active_is_remote_https: bool,
) -> LocalDomainAction {
    if active_is_remote_https || no_local_domain {
        LocalDomainAction::Skip
    } else if local_domain {
        LocalDomainAction::Enable
    } else if can_prompt {
        LocalDomainAction::Prompt
    } else {
        LocalDomainAction::Skip
    }
}

pub(super) fn should_auto_open_browser(
    can_prompt: bool,
    no_open: bool,
    desktop_available: bool,
) -> bool {
    can_prompt && !no_open && desktop_available
}

pub(super) fn try_open_browser_with(
    url: &str,
    opener: impl FnOnce(&str) -> Result<(), String>,
    out: &mut dyn Write,
) {
    match opener(url) {
        Ok(()) => {
            let _ = writeln!(out, "Opened {} in your default browser.", sanitize(url));
        }
        Err(err) => {
            let _ = writeln!(
                out,
                "Could not open browser automatically ({}). Open {} manually.",
                sanitize(&err),
                sanitize(url)
            );
        }
    }
}

fn ask_local_domain_choice(
    color_stderr: bool,
    domain_origin: &str,
    loopback_origin: &str,
) -> WizardChoice {
    let items = [
        (
            WizardChoice::EnableLocalDomain,
            domain_origin,
            "By name, no ports, trusted HTTPS. Needs administrator approval once.",
        ),
        (
            WizardChoice::UseLoopback,
            loopback_origin,
            "By port. Nothing extra to set up.",
        ),
    ];
    match org_cli_shell::prompt::select_on_stderr(
        color_stderr,
        "How should you reach this instance?",
        &items,
        Some(WizardChoice::EnableLocalDomain),
    ) {
        Ok(choice) => choice,
        Err(_) => WizardChoice::Cancelled,
    }
}

pub(super) fn run_local_domain_step_with(
    target: DomainStepTarget<'_>,
    initial_status: Option<org_host_setup::LocalDomainView>,
    prompt_choice: impl FnOnce(&str, &str) -> WizardChoice,
    enable_fn: impl FnOnce() -> Result<org_host_setup::LocalDomainView, org_host_setup::HostCliError>,
    out: &mut dyn Write,
    notice_out: &mut dyn Write,
) -> Option<String> {
    let named = target
        .instance_name
        .filter(|n| !n.is_empty() && *n != "default");
    let (enable_cmd, disable_cmd) = match named {
        Some(name) => {
            let clean = sanitize(name);
            (
                format!("agentic-org domain enable --name {clean}"),
                format!("agentic-org domain disable --name {clean}"),
            )
        }
        None => (
            "agentic-org domain enable".to_owned(),
            "agentic-org domain disable".to_owned(),
        ),
    };
    let mut target_domain = match named {
        Some(name) => format!("{name}.agentic-org.internal"),
        None => "agentic-org.internal".to_owned(),
    };
    let mut target_origin = format!("https://{target_domain}");
    if let Some(view) = initial_status {
        if !view.domain.is_empty() {
            target_domain = view.domain;
            target_origin = format!("https://{target_domain}");
        }
        if !view.origin.is_empty() {
            target_origin = view.origin;
        }
        if view.enabled {
            let _ = writeln!(out, "Local domain: {} (enabled)", sanitize(&target_origin));
            return Some(target_origin);
        }
    }
    if target.action == LocalDomainAction::Prompt {
        match prompt_choice(&target_origin, target.loopback_origin) {
            WizardChoice::EnableLocalDomain => {}
            WizardChoice::UseLoopback => {
                let _ = writeln!(
                    out,
                    "Local domain: skipped (using {}). Enable anytime with `{enable_cmd}`.",
                    sanitize(target.loopback_origin)
                );
                return None;
            }
            WizardChoice::Cancelled => {
                let _ = writeln!(
                    out,
                    "Local domain: skipped (prompt cancelled). Continuing on loopback HTTP; run `{enable_cmd}` anytime."
                );
                return None;
            }
        }
    }
    let notice = org_host_setup::local_domain_elevation_notice(
        &sanitize(&target_domain),
        &enable_cmd,
        &disable_cmd,
    );
    let _ = writeln!(notice_out, "\n{notice}\n");
    let _ = notice_out.flush();
    let _ = writeln!(out, "Enabling {}...", sanitize(&target_origin));
    let _ = out.flush();
    match enable_fn() {
        Ok(view) if view.enabled => {
            let _ = writeln!(out, "Local domain: {} (enabled)", sanitize(&view.origin));
            Some(view.origin)
        }
        Ok(view) => {
            if let Some(cmd) = view.headless_fallback_command {
                let _ = writeln!(
                    out,
                    "Local domain: skipped (non-interactive session). Continuing on loopback HTTP; run `{}` anytime.",
                    sanitize(&cmd)
                );
            } else {
                let detail = view
                    .last_error
                    .or_else(|| view.issues.into_iter().next())
                    .unwrap_or_else(|| "not enabled".to_owned());
                let _ = writeln!(
                    out,
                    "Local domain: skipped ({}). Continuing on loopback HTTP; run `{enable_cmd}` anytime.",
                    sanitize(&detail)
                );
            }
            None
        }
        Err(err) if err.kind == org_host_setup::HostCliErrorKind::Cancelled => {
            let _ = writeln!(
                out,
                "Local domain: skipped (admin prompt cancelled). Continuing on loopback HTTP; run `{enable_cmd}` anytime."
            );
            None
        }
        Err(err) => {
            let _ = writeln!(
                out,
                "Local domain: skipped ({}). Continuing on loopback HTTP; run `{enable_cmd}` anytime.",
                sanitize(&err.message)
            );
            None
        }
    }
}

fn parse_remote_bind_flags(
    remote: bool,
    has_port: bool,
    options: &BTreeMap<String, String>,
) -> Result<Option<org_host_setup::RemoteBind>, String> {
    let explicit_bind = options.get("--bind").map(String::as_str);
    let origin = options.get("--origin").map(String::as_str);
    let tls_cert = options.get("--tls-cert").map(std::path::Path::new);
    let tls_key = options.get("--tls-key").map(std::path::Path::new);

    if remote && explicit_bind.is_some() {
        return Err(
            "--remote is a shortcut for --bind 0.0.0.0:7420; pass --remote or --bind, not both"
                .into(),
        );
    }
    let bind = if remote {
        Some(DEFAULT_REMOTE_BIND)
    } else {
        explicit_bind
    };
    let Some(bind) = bind else {
        if origin.is_some() {
            return Err("--origin requires --remote or --bind <IP:port>".into());
        }
        if tls_cert.is_some() || tls_key.is_some() {
            return Err("--tls-cert and --tls-key require --remote or --bind <IP:port>".into());
        }
        return Ok(None);
    };
    if has_port {
        return Err(
            "--port is not used with --remote or --bind; include the port in --bind <IP:port>"
                .into(),
        );
    }
    org_host_setup::RemoteBind::parse(bind, origin, tls_cert, tls_key).map(Some)
}

fn parse_federation_flags(
    accept_satellites: bool,
    bind: Option<&str>,
    advertise: Option<&str>,
) -> Result<Option<org_host_setup::FederationConfig>, String> {
    if accept_satellites && bind.is_some() {
        return Err(
            "--accept-satellites is a shortcut for --federation-bind 0.0.0.0:7443; pass one or \
             the other"
                .into(),
        );
    }
    let effective_bind = if accept_satellites {
        Some(DEFAULT_SATELLITE_BIND)
    } else {
        bind
    };
    match (effective_bind, advertise) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(
            "--federation-advertise requires --accept-satellites or --federation-bind <IP:port>"
                .into(),
        ),
        (Some(bind), adv) => {
            let entries: Vec<String> = match adv {
                None => Vec::new(),
                Some(raw) => {
                    if raw.trim().is_empty() {
                        return Err(
                            "--federation-advertise needs at least one hostname or IP address"
                                .into(),
                        );
                    }
                    raw.split(',').map(str::to_owned).collect()
                }
            };
            org_host_setup::FederationConfig::parse(bind, entries).map(Some)
        }
    }
}

/// Asks for the port on the terminal: the question goes to standard error, so standard
/// output carries only setup's report.
fn ask_port(address: &str) -> Result<Option<u16>, String> {
    let mut err = std::io::stderr();
    write!(
        err,
        "Address: {address}  (Enter to accept, or type a port) "
    )
    .and_then(|()| err.flush())
    .map_err(|e| e.to_string())?;
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    match line.trim() {
        "" => Ok(None),
        port => port
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .map(Some)
            .ok_or_else(|| format!("{port:?} is not a port from 1 to 65535; nothing was saved")),
    }
}
