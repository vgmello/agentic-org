//! Interactive Kiri-style local-domain wizard step and OS reassurance notice for `agentic-org setup`.

use std::io::Write;

use org_cli_shell::terminal::sanitize;
use org_host_setup::LocalDomainNoticeTiming;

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

pub(super) fn is_local_loopback_or_internal_origin(origin: &str) -> bool {
    origin.starts_with("http://127.0.0.1:")
        || origin.starts_with("http://[::1]:")
        || origin == "https://agentic-org.internal"
        || (origin.starts_with("https://") && origin.ends_with(".agentic-org.internal"))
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

pub(super) fn ask_local_domain_choice(
    color_stderr: bool,
    domain_origin: &str,
    loopback_origin: &str,
    router_ready: bool,
) -> WizardChoice {
    let hint = if router_ready {
        "By name, no ports, trusted HTTPS. Instant — shared router already active."
    } else {
        "By name, no ports, trusted HTTPS. Needs administrator approval once per machine."
    };
    let items = [
        (WizardChoice::EnableLocalDomain, domain_origin, hint),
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
    if target.action == LocalDomainAction::Skip {
        return None;
    }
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
        None => "app.agentic-org.internal".to_owned(),
    };
    let mut target_origin = format!("https://{target_domain}");
    let mut router_already_ready = false;
    if let Some(view) = initial_status {
        router_already_ready = view.os_dns_configured
            && view.os_socket_activation_installed
            && view.os_socket_activation_active
            && view.os_ca_trusted;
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

    if !router_already_ready {
        let timing = match target.action {
            LocalDomainAction::Prompt => LocalDomainNoticeTiming::BeforeChoice,
            LocalDomainAction::Enable => LocalDomainNoticeTiming::DirectEnable,
            LocalDomainAction::Skip => return None,
        };
        let notice = org_host_setup::local_domain_elevation_notice(
            &sanitize(&target_domain),
            &enable_cmd,
            &disable_cmd,
            timing,
        );
        let _ = writeln!(notice_out, "\n{notice}\n");
        let _ = notice_out.flush();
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
