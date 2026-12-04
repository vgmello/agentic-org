//! `agentic-org domain`: manage the shared machine-wide local HTTPS ingress router and per-HQ
//! routes (`https://<name>.agentic-org.internal` + `https://agentic-org.internal/__hqs`,
//! `ADR-0047`), plus the hidden PID 1 / privileged internal helpers (`_apply-root`, `_router`).

mod disable;
mod doctor;
mod enable;
mod internal;
mod status;
mod uninstall_router;

use clap::{Args, Subcommand};
use org_cli_shell::context::ExecutionContext;
use org_cli_shell::terminal::sanitize;
use org_host_setup::LocalDomainView;

use crate::error::CliError;

const EXAMPLES: &str = "Examples:
  agentic-org domain status
  agentic-org domain enable
  agentic-org domain enable --name lab
  agentic-org domain doctor --json
  agentic-org domain disable --name lab
  agentic-org domain uninstall-router";

#[derive(Args, Debug)]
#[command(after_help = EXAMPLES)]
pub(crate) struct DomainArgs {
    #[command(subcommand)]
    command: DomainCommand,
}

const ENABLE_EXAMPLES: &str = "Examples:
  agentic-org domain enable
  sudo agentic-org domain enable
  agentic-org domain enable --name lab --json";

const DISABLE_EXAMPLES: &str = "Examples:
  agentic-org domain disable
  agentic-org domain disable --name lab --json";

const UNINSTALL_ROUTER_EXAMPLES: &str = "Examples:
  agentic-org domain uninstall-router
  sudo agentic-org domain uninstall-router --user alice";

const STATUS_EXAMPLES: &str = "Examples:
  agentic-org domain status
  agentic-org domain status --json";

const DOCTOR_EXAMPLES: &str = "Examples:
  agentic-org domain doctor
  agentic-org domain doctor --json";

const APPLY_ROOT_EXAMPLES: &str = "Examples:
  agentic-org domain _apply-root --spec /path/to/local-ingress-spec.json";

const ROUTER_EXAMPLES: &str = "Examples:
  agentic-org domain _router --state-dir /path/to/agentic-org/local-ingress";

#[derive(Subcommand, Debug)]
enum DomainCommand {
    /// Enable https://<name>.agentic-org.internal local HTTPS ingress for an HQ
    /// Use when: installing the shared machine router once and registering this HQ with trusted local HTTPS.
    #[command(verbatim_doc_comment, after_help = ENABLE_EXAMPLES)]
    Enable(enable::EnableArgs),
    /// Disable local HTTPS ingress for this HQ and revert to Tier-1 loopback HTTP (no admin prompt)
    /// Use when: unregistering this HQ from the shared machine router without affecting other HQs.
    #[command(verbatim_doc_comment, after_help = DISABLE_EXAMPLES)]
    Disable(disable::DisableArgs),
    /// Uninstall the shared machine-wide local HTTPS router, split-DNS, and Machine Local Root CA
    /// Use when: removing all OS-level local-domain artifacts from this machine.
    #[command(name = "uninstall-router", verbatim_doc_comment, after_help = UNINSTALL_ROUTER_EXAMPLES)]
    UninstallRouter(uninstall_router::UninstallRouterArgs),
    /// Show local HTTPS domain ingress status for this HQ and the shared machine router
    /// Use when: checking whether https://<name>.agentic-org.internal and the shared router are active.
    #[command(verbatim_doc_comment, after_help = STATUS_EXAMPLES)]
    Status(status::StatusArgs),
    /// Run read-only diagnostics for the shared local HTTPS router and this HQ's route
    /// Use when: verifying :443 conflicts, DNS resolution, CA trust, router status, and live TLS handshake.
    #[command(verbatim_doc_comment, after_help = DOCTOR_EXAMPLES)]
    Doctor(doctor::DoctorArgs),
    /// Internal privileged helper that applies a validated local-ingress root spec file
    /// Use when: invoked by privilege elevation (`pkexec`/`osascript`) to apply OS local-ingress artifacts.
    #[command(name = "_apply-root", hide = true, verbatim_doc_comment, after_help = APPLY_ROOT_EXAMPLES)]
    ApplyRoot(internal::ApplyRootArgs),
    /// Internal long-lived PID 1-activated shared machine-wide local HTTPS router
    /// Use when: launched by systemd or launchd socket activation on 127.0.0.2 (:443, :80, UDP DNS).
    #[command(name = "_router", hide = true, verbatim_doc_comment, after_help = ROUTER_EXAMPLES)]
    Router(internal::RouterArgs),
}

pub(crate) fn run(args: DomainArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    match args.command {
        DomainCommand::Enable(args) => enable::run(args, ctx),
        DomainCommand::Disable(args) => disable::run(args, ctx),
        DomainCommand::UninstallRouter(args) => uninstall_router::run(args, ctx),
        DomainCommand::Status(args) => status::run(args, ctx),
        DomainCommand::Doctor(args) => doctor::run(args, ctx),
        DomainCommand::ApplyRoot(args) => internal::apply_root(args),
        DomainCommand::Router(args) => internal::router(args),
    }
}

pub(super) fn render_view(
    view: &LocalDomainView,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    if ctx.modes().json {
        return Ok(ctx.write_json(view)?);
    }
    if ctx.modes().quiet {
        let out = if view.active_origin.is_empty() {
            view.origin.as_str()
        } else {
            view.active_origin.as_str()
        };
        return Ok(ctx.out(&format!("{}\n", sanitize(out)))?);
    }

    let state = if view.enabled { "enabled" } else { "disabled" };
    let ip = view.loopback_ip.as_deref().unwrap_or("127.0.0.2");
    let port = view.dns_port.unwrap_or(15352);
    let mut lines = vec![
        format!("Local domain: {} ({state})", sanitize(&view.origin)),
        format!("Active origin: {}", sanitize(&view.active_origin)),
        format!("HQ switcher: {}", sanitize(&view.switcher_url)),
        format!(
            "Machine router: {} ({}:443, :80, UDP:{port})",
            if view.router_running {
                "running"
            } else {
                "stopped"
            },
            sanitize(ip)
        ),
        format!("HQ route registered: {}", yes_no(view.route_registered)),
        format!("OS split-DNS: {}", yes_no(view.os_dns_configured)),
        format!(
            "OS socket activation: installed={}, active={}",
            yes_no(view.os_socket_activation_installed),
            yes_no(view.os_socket_activation_active),
        ),
        format!("OS CA trust: {}", yes_no(view.os_ca_trusted)),
    ];
    append_optional_view_lines(view, &mut lines);
    lines.push(String::new());
    Ok(ctx.out(&lines.join("\n"))?)
}

fn append_optional_view_lines(view: &LocalDomainView, lines: &mut Vec<String>) {
    if view.pending {
        lines.push("Transition: in progress".to_owned());
    }
    if let Some(port) = view.redirect_legacy_port {
        lines.push(format!(
            "Legacy Tier-1 redirect: active on 127.0.0.1:{port} (302)"
        ));
    }
    if let Some(fp) = &view.ca_fingerprint {
        lines.push(format!("Machine CA fingerprint: {}", sanitize(fp)));
    }
    if let Some(fp) = &view.leaf_fingerprint {
        lines.push(format!("Leaf SPKI SHA-256: {}", sanitize(fp)));
    }
    if let Some(err) = &view.last_error {
        lines.push(format!("Last error: {}", sanitize(err)));
    }
    if let Some(cmd) = &view.headless_fallback_command {
        lines.push(format!(
            "Privileged OS setup required. Run:\n  {}",
            sanitize(cmd)
        ));
    }
    for issue in &view.issues {
        lines.push(format!("Note: {}", sanitize(issue)));
    }
}

fn yes_no(flag: bool) -> &'static str {
    if flag {
        "yes"
    } else {
        "no"
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use org_cli_shell::context::testing::{captured, tty};
    use org_cli_shell::context::Modes;

    use super::*;
    use crate::cli::{Cli, TopCommand};

    #[test]
    fn domain_subcommands_parse_and_hide_internal_helpers() {
        let enable =
            Cli::try_parse_from(["agentic-org", "domain", "enable", "--name", "lab", "--json"])
                .expect("domain enable parses");
        assert!(enable.global.json);
        assert!(matches!(
            enable.command,
            Some(TopCommand::Domain(DomainArgs {
                command: DomainCommand::Enable(_)
            }))
        ));

        let disable = Cli::try_parse_from(["agentic-org", "domain", "disable", "--user", "alice"])
            .expect("domain disable parses");
        assert!(matches!(
            disable.command,
            Some(TopCommand::Domain(DomainArgs {
                command: DomainCommand::Disable(_)
            }))
        ));

        let uninstall = Cli::try_parse_from(["agentic-org", "domain", "uninstall-router"])
            .expect("domain uninstall-router parses");
        assert!(matches!(
            uninstall.command,
            Some(TopCommand::Domain(DomainArgs {
                command: DomainCommand::UninstallRouter(_)
            }))
        ));

        let status =
            Cli::try_parse_from(["agentic-org", "domain", "status"]).expect("domain status parses");
        assert!(matches!(
            status.command,
            Some(TopCommand::Domain(DomainArgs {
                command: DomainCommand::Status(_)
            }))
        ));

        let doctor = Cli::try_parse_from(["agentic-org", "domain", "doctor", "--json"])
            .expect("domain doctor parses");
        assert!(matches!(
            doctor.command,
            Some(TopCommand::Domain(DomainArgs {
                command: DomainCommand::Doctor(_)
            }))
        ));

        let apply = Cli::try_parse_from([
            "agentic-org",
            "domain",
            "_apply-root",
            "--spec",
            "/tmp/spec.json",
        ])
        .expect("_apply-root parses");
        assert!(matches!(
            apply.command,
            Some(TopCommand::Domain(DomainArgs {
                command: DomainCommand::ApplyRoot(_)
            }))
        ));

        let router = Cli::try_parse_from([
            "agentic-org",
            "domain",
            "_router",
            "--state-dir",
            "/tmp/local-ingress",
        ])
        .expect("_router parses");
        assert!(matches!(
            router.command,
            Some(TopCommand::Domain(DomainArgs {
                command: DomainCommand::Router(_)
            }))
        ));

        let mut cmd = crate::cli::command();
        let domain_cmd = cmd
            .find_subcommand_mut("domain")
            .expect("domain subcommand");
        let help = domain_cmd.render_long_help().to_string();
        assert!(
            !help.contains("_apply-root"),
            "internal command must stay hidden: {help}"
        );
        assert!(
            !help.contains("_router"),
            "internal command must stay hidden: {help}"
        );
        assert!(help.contains("enable"), "{help}");
        assert!(help.contains("disable"), "{help}");
        assert!(help.contains("uninstall-router"), "{help}");
        assert!(help.contains("status"), "{help}");
        assert!(help.contains("doctor"), "{help}");
    }

    #[test]
    fn render_view_escapes_hostile_strings_and_surfaces_headless_command() {
        let view = LocalDomainView {
            enabled: false,
            domain: "app.agentic-org.internal".into(),
            origin: "https://app.agentic-org.internal".into(),
            active_origin: "http://127.0.0.1:7420".into(),
            switcher_url: "https://agentic-org.internal/__hqs".into(),
            loopback_ip: Some("127.0.0.2".into()),
            dns_port: Some(15352),
            redirect_legacy_port: None,
            ca_fingerprint: None,
            leaf_fingerprint: None,
            os_dns_configured: false,
            os_socket_activation_installed: false,
            os_socket_activation_active: false,
            os_ca_trusted: false,
            router_running: false,
            route_registered: false,
            headless_fallback_command: Some("sudo /usr/local/bin/agentic-org domain enable".into()),
            pending: false,
            last_error: None,
            issues: vec!["bad\u{1b}[2Jnote".into()],
        };
        let (mut ctx, streams) = captured(Modes::default(), tty(Some(80)), &[]);
        render_view(&view, &mut ctx).unwrap();
        let text = streams.stdout.text();
        assert!(
            text.contains("sudo /usr/local/bin/agentic-org domain enable"),
            "{text}"
        );
        assert!(
            text.contains("https://agentic-org.internal/__hqs"),
            "{text}"
        );
        assert!(
            !text.contains('\u{1b}'),
            "raw escape sequence leaked: {text:?}"
        );
    }
}
