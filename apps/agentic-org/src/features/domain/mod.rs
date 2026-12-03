//! `agentic-org domain`: manage the Main HQ local HTTPS domain (`https://agentic-org.internal`,
//! ADR-0046), plus the hidden PID 1 / privileged internal helpers (`_apply-root`, `_fd-holder`).

mod disable;
mod doctor;
mod enable;
mod internal;
mod status;

use clap::{Args, Subcommand};
use org_cli_shell::context::ExecutionContext;
use org_cli_shell::terminal::sanitize;
use org_host_setup::LocalDomainView;

use crate::error::CliError;

const EXAMPLES: &str = "Examples:
  agentic-org domain status
  agentic-org domain enable
  sudo agentic-org domain enable
  agentic-org domain doctor --json
  agentic-org domain disable";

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
  sudo agentic-org domain disable
  agentic-org domain disable --name lab --json";

const STATUS_EXAMPLES: &str = "Examples:
  agentic-org domain status
  agentic-org domain status --json";

const DOCTOR_EXAMPLES: &str = "Examples:
  agentic-org domain doctor
  agentic-org domain doctor --json";

const APPLY_ROOT_EXAMPLES: &str = "Examples:
  agentic-org domain _apply-root --spec /tmp/local-ingress-spec.json";

const FD_HOLDER_EXAMPLES: &str = "Examples:
  agentic-org domain _fd-holder --socket /run/user/1000/agentic-org/local-ingress.sock";

#[derive(Subcommand, Debug)]
enum DomainCommand {
    /// Enable https://agentic-org.internal local HTTPS domain ingress
    /// Use when: upgrading this HQ instance to https://agentic-org.internal with trusted local HTTPS and split-DNS.
    #[command(verbatim_doc_comment, after_help = ENABLE_EXAMPLES)]
    Enable(enable::EnableArgs),
    /// Disable https://agentic-org.internal and revert to Tier-1 loopback HTTP
    /// Use when: turning off local domain ingress and removing OS split-DNS, socket activation, and Local CA trust.
    #[command(verbatim_doc_comment, after_help = DISABLE_EXAMPLES)]
    Disable(disable::DisableArgs),
    /// Show local HTTPS domain ingress status
    /// Use when: checking whether https://agentic-org.internal, split-DNS, socket activation, and CA trust are active.
    #[command(verbatim_doc_comment, after_help = STATUS_EXAMPLES)]
    Status(status::StatusArgs),
    /// Run read-only diagnostics for https://agentic-org.internal ingress
    /// Use when: verifying wildcard :443 conflicts, DNS resolution, CA trust, socket activation, and live TLS handshake.
    #[command(verbatim_doc_comment, after_help = DOCTOR_EXAMPLES)]
    Doctor(doctor::DoctorArgs),
    /// Internal privileged helper that applies a validated local-ingress root spec file
    /// Use when: invoked by privilege elevation (`pkexec`/`osascript`) to apply OS local-ingress artifacts.
    #[command(name = "_apply-root", hide = true, verbatim_doc_comment, after_help = APPLY_ROOT_EXAMPLES)]
    ApplyRoot(internal::ApplyRootArgs),
    /// Internal long-lived PID 1-activated FD holder serving :443 and :80 over SCM_RIGHTS
    /// Use when: launched by systemd or launchd socket activation to hand :443 and :80 listeners to `org-host`.
    #[command(name = "_fd-holder", hide = true, verbatim_doc_comment, after_help = FD_HOLDER_EXAMPLES)]
    FdHolder(internal::FdHolderArgs),
}

pub(crate) fn run(args: DomainArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    match args.command {
        DomainCommand::Enable(args) => enable::run(args, ctx),
        DomainCommand::Disable(args) => disable::run(args, ctx),
        DomainCommand::Status(args) => status::run(args, ctx),
        DomainCommand::Doctor(args) => doctor::run(args, ctx),
        DomainCommand::ApplyRoot(args) => internal::apply_root(args),
        DomainCommand::FdHolder(args) => internal::fd_holder(args),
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
    let mut lines = vec![
        format!("Local domain: {} ({state})", sanitize(&view.origin)),
        format!("Active origin: {}", sanitize(&view.active_origin)),
        format!(
            "DNS responder: {}",
            if view.dns_running {
                let ip = view.loopback_ip.as_deref().unwrap_or("127.0.0.2");
                let port = view.dns_port.unwrap_or(15352);
                format!("running ({}:{port})", sanitize(ip))
            } else {
                "stopped".to_owned()
            }
        ),
        format!(
            "HTTP :80 redirect: {}",
            if view.redirect_http_active {
                "active (308)"
            } else {
                "inactive"
            }
        ),
        format!("OS split-DNS: {}", yes_no(view.os_dns_configured)),
        format!(
            "OS socket activation: installed={}, active={}, bridge_socket={}",
            yes_no(view.os_socket_activation_installed),
            yes_no(view.os_socket_activation_active),
            yes_no(view.bridge_socket_present)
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
        lines.push(format!("Local CA fingerprint: {}", sanitize(fp)));
    }
    if let Some(fp) = &view.leaf_fingerprint {
        lines.push(format!("Leaf fingerprint: {}", sanitize(fp)));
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

        let holder = Cli::try_parse_from([
            "agentic-org",
            "domain",
            "_fd-holder",
            "--socket",
            "/tmp/local-ingress.sock",
        ])
        .expect("_fd-holder parses");
        assert!(matches!(
            holder.command,
            Some(TopCommand::Domain(DomainArgs {
                command: DomainCommand::FdHolder(_)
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
            !help.contains("_fd-holder"),
            "internal command must stay hidden: {help}"
        );
        assert!(help.contains("enable"), "{help}");
        assert!(help.contains("disable"), "{help}");
        assert!(help.contains("status"), "{help}");
        assert!(help.contains("doctor"), "{help}");
    }

    #[test]
    fn render_view_escapes_hostile_strings_and_surfaces_headless_command() {
        let view = LocalDomainView {
            enabled: false,
            domain: "agentic-org.internal".into(),
            origin: "https://agentic-org.internal".into(),
            active_origin: "http://127.0.0.1:7420".into(),
            loopback_ip: Some("127.0.0.2".into()),
            dns_port: Some(15352),
            dns_running: false,
            redirect_http_active: false,
            redirect_legacy_port: None,
            ca_fingerprint: None,
            leaf_fingerprint: None,
            os_dns_configured: false,
            os_socket_activation_installed: false,
            os_socket_activation_active: false,
            os_ca_trusted: false,
            bridge_socket_present: false,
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
            !text.contains('\u{1b}'),
            "raw escape sequence leaked: {text:?}"
        );
    }
}
