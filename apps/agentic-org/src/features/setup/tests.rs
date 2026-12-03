//! `setup`: its help, its refusal order and its federation flags.
use org_cli_shell::context::testing::{captured, tty};
use org_cli_shell::context::Modes;
use org_cli_shell::error::CliDiagnostic;
use org_cli_shell::terminal::Terminal;

use super::run::{run_as, SetUp, SetupError, HELP};

/// The text of a refusal, whatever its exit code.
trait Message {
    fn message(&self) -> &str;
}

impl Message for SetupError {
    fn message(&self) -> &str {
        match self {
            Self::Usage(message) | Self::Failed(message) => message,
        }
    }
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// X5 review V-d: the help says what setup does on every system it runs on.
#[test]
fn the_help_names_no_one_system() {
    for help in [
        HELP,
        crate::cli::command()
            .render_long_help()
            .to_string()
            .as_str(),
    ] {
        assert!(!help.contains("Mac"), "{help}");
    }
    assert!(HELP.starts_with("Set up this computer's instance"));
}

/// A user who may not own a service is refused before setup reads or makes anything:
/// before its options are even parsed, so no instance is reserved, no custody is made
/// and no service is registered. Help and the satellite refusal read nothing and are
/// answered to anyone.
#[test]
fn a_user_who_may_not_run_the_service_is_refused_before_setup_reads_anything() {
    let refusal = || Err("the service does not run as this user".to_owned());
    for list in [
        vec![],
        vec!["--name", "lab"],
        vec!["--port", "7420"],
        // Refused as the user, not as a bad option: nothing was parsed yet.
        vec!["--frobnicate"],
        vec!["--port", "not-a-port"],
    ] {
        assert_eq!(
            run_as(&args(&list), refusal, false, &mut Vec::new()),
            Err(SetupError::Failed(
                "the service does not run as this user".into()
            )),
            "{list:?}"
        );
    }
    let unasked = || -> Result<(), String> { panic!("asked who runs a help query") };
    assert_eq!(
        run_as(&args(&["--help"]), unasked, false, &mut Vec::new()),
        Ok(SetUp::Help)
    );
    let unasked = || -> Result<(), String> { panic!("asked before the satellite refusal") };
    assert!(
        run_as(&args(&["--satellite"]), unasked, false, &mut Vec::new())
            .unwrap_err()
            .message()
            .contains("setup creates HQ only")
    );
    // The composition's own check is the host's rule for this process's user.
    assert_eq!(
        org_host::Config::refuse_root().is_err(),
        org_socket::effective_uid() == 0
    );
}

#[test]
fn federation_flags_are_validated_before_setup_runs() {
    let allow = || Ok(());
    let no_bind = run_as(
        &args(&["--federation-advertise", "hq.example.com"]),
        allow,
        false,
        &mut Vec::new(),
    )
    .unwrap_err();
    let no_bind = no_bind.message();
    assert!(no_bind.contains("--federation-bind"), "{no_bind}");
    let bad_bind = run_as(
        &args(&["--federation-bind", "0.0.0.0:0"]),
        allow,
        false,
        &mut Vec::new(),
    )
    .unwrap_err();
    let bad_bind = bad_bind.message();
    assert!(bad_bind.contains("1 to 65535"), "{bad_bind}");
    let bad_adv = run_as(
        &args(&[
            "--federation-bind",
            "0.0.0.0:7443",
            "--federation-advertise",
            "hq.example.com:7443",
        ]),
        allow,
        false,
        &mut Vec::new(),
    )
    .unwrap_err();
    let bad_adv = bad_adv.message();
    assert!(bad_adv.contains("without a port"), "{bad_adv}");
    for empty_adv in ["", ",,,", "büro.example.com"] {
        assert!(
            run_as(
                &args(&[
                    "--federation-bind",
                    "0.0.0.0:7443",
                    "--federation-advertise",
                    empty_adv,
                ]),
                allow,
                false,
                &mut Vec::new(),
            )
            .is_err(),
            "--federation-advertise {empty_adv:?} should be refused"
        );
    }
    let with_cfg = run_as(
        &args(&[
            "--non-interactive",
            "--config",
            "/tmp/nonexistent.json",
            "--federation-bind",
            "0.0.0.0:7443",
        ]),
        allow,
        false,
        &mut Vec::new(),
    )
    .unwrap_err();
    let with_cfg = with_cfg.message();
    assert!(with_cfg.contains("not used with --config"), "{with_cfg}");
}

/// NB-02: a command line setup cannot use is a usage error (exit 2), decided before anyone
/// is asked who runs it; a refusal of the user stays exit 1.
#[test]
fn a_command_line_setup_cannot_use_is_exit_2() {
    let allow = || Ok(());
    for list in [
        &["--bogus"][..],
        &["--port", "0"],
        &["--port", "70000"],
        &["--port"],
        &["--name", "a", "--name", "b"],
        &["--non-interactive"],
        &["--config", "/tmp/x.json"],
        &[
            "--non-interactive",
            "--config",
            "/tmp/x.json",
            "--port",
            "7420",
        ],
        &["--federation-advertise", "hq.example.com"],
        &["--federation-bind", "0.0.0.0:0"],
        &["--satellite"],
    ] {
        let error = run_as(&args(list), allow, false, &mut Vec::new()).unwrap_err();
        assert!(matches!(error, SetupError::Usage(_)), "{list:?}: {error:?}");
        assert_eq!(
            crate::error::CliError::from(error).exit_code(),
            2,
            "{list:?}"
        );
    }
    let root = || Err("the service does not run as this user".to_owned());
    let refused = run_as(&args(&["--name", "lab"]), root, false, &mut Vec::new()).unwrap_err();
    assert_eq!(crate::error::CliError::from(refused).exit_code(), 1);
}

/// NB-02: `--json`, `-q`/`--quiet` and `--dry-run` written after setup's own words (where
/// the global parser does not read them) are refused too, before anything else is read.
#[test]
fn global_flags_after_setups_words_are_refused_not_ignored() {
    for (list, flag) in [
        (&["--name", "lab", "--json"][..], "--json"),
        (&["--name", "lab", "-q"], "--quiet"),
        (&["--port", "7421", "--quiet"], "--quiet"),
        (&["--name", "lab", "--format", "json"], "--format"),
        (&["--name", "lab", "--format=yaml"], "--format"),
        (&["--name", "lab", "--dry-run"], "--dry-run"),
        (
            &["--non-interactive", "--config", "/tmp/x.json", "--json"],
            "--json",
        ),
    ] {
        let unasked = || -> Result<(), String> { panic!("asked who runs a refused line") };
        let error = run_as(&args(list), unasked, false, &mut Vec::new()).unwrap_err();
        assert_eq!(
            error,
            SetupError::Usage(format!("`setup` does not take {flag}")),
            "{list:?}"
        );
        let error = crate::error::CliError::from(error);
        assert_eq!(error.exit_code(), 2);
        assert_eq!(error.help().as_deref(), Some("agentic-org setup --help"));
    }
}

/// B-03: setup asks for its port only when someone can be asked: never under `--no-input`,
/// `AGENTIC_ORG_NO_INPUT=1` or `--no-input` among its own words, even with every stream a
/// terminal, and never without a terminal on standard input and standard error.
#[test]
fn no_input_never_prompts_even_on_a_terminal() {
    let none: [String; 0] = [];
    let (ctx, _) = captured(Modes::default(), tty(Some(80)), &[]);
    assert!(super::may_ask(&ctx, &none), "a terminal is asked");
    let no_input = Modes {
        no_input: true,
        ..Modes::default()
    };
    let (ctx, _) = captured(no_input, tty(Some(80)), &[]);
    assert!(!super::may_ask(&ctx, &none), "--no-input");
    for value in ["1", "true"] {
        let (ctx, _) = captured(
            Modes::default(),
            tty(Some(80)),
            &[(org_cli_shell::context::NO_INPUT_ENV, value)],
        );
        assert!(!super::may_ask(&ctx, &none), "AGENTIC_ORG_NO_INPUT={value}");
    }
    let (ctx, _) = captured(Modes::default(), tty(Some(80)), &[]);
    assert!(!super::may_ask(
        &ctx,
        &args(&["--name", "lab", "--no-input"])
    ));
    let (ctx, _) = captured(Modes::default(), Terminal::piped(), &[]);
    assert!(!super::may_ask(&ctx, &none), "no terminal");
    // `--no-input`, `--local-domain`, and `--no-local-domain` among setup's words are accepted
    // flags, not unknown arguments: the line is read past them (to the bad port here).
    let allow = || Ok(());
    for list in [
        &["--no-input", "--port", "0"][..],
        &["--local-domain", "--port", "0"],
        &["--no-local-domain", "--port", "0"],
    ] {
        let error = run_as(&args(list), allow, false, &mut Vec::new()).unwrap_err();
        assert!(
            error.message().contains("--port must be"),
            "{list:?}: {error:?}"
        );
    }
    for bad in [
        &["--local-domain", "--no-local-domain"][..],
        &["--local-domain", "--remote"],
        &["--local-domain", "--bind", "0.0.0.0:7420"],
        &[
            "--non-interactive",
            "--config",
            "/tmp/x.json",
            "--local-domain",
        ],
        &[
            "--non-interactive",
            "--config",
            "/tmp/x.json",
            "--no-local-domain",
        ],
    ] {
        let err = run_as(&args(bad), allow, false, &mut Vec::new()).unwrap_err();
        assert!(matches!(err, SetupError::Usage(_)), "{bad:?}: {err:?}");
        assert!(
            err.message().contains("local-domain"),
            "{bad:?}: expected local-domain usage error, got {:?}",
            err.message()
        );
    }
    assert!(HELP.contains("--local-domain"));
    assert!(HELP.contains("--no-local-domain"));
}

#[test]
fn local_domain_wizard_action_notice_and_sanitized_fallbacks() {
    use super::run::{
        resolve_local_domain_action, run_local_domain_step_with, DomainStepTarget,
        LocalDomainAction, WizardChoice,
    };
    use org_host_setup::{HostCliError, LocalDomainView};

    // Action resolution matrix: interactive asks, `--local-domain` enables even under `--no-input`,
    // `--no-local-domain` / remote HTTPS / non-interactive without `--local-domain` skip.
    assert_eq!(
        resolve_local_domain_action(true, false, false, false),
        LocalDomainAction::Prompt
    );
    assert_eq!(
        resolve_local_domain_action(true, true, false, false),
        LocalDomainAction::Enable
    );
    assert_eq!(
        resolve_local_domain_action(false, true, false, false),
        LocalDomainAction::Enable
    );
    assert_eq!(
        resolve_local_domain_action(true, false, true, false),
        LocalDomainAction::Skip
    );
    assert_eq!(
        resolve_local_domain_action(false, false, false, false),
        LocalDomainAction::Skip
    );
    assert_eq!(
        resolve_local_domain_action(true, true, false, true),
        LocalDomainAction::Skip
    );

    let view = |enabled: bool| LocalDomainView {
        enabled,
        domain: "agentic-org.internal".to_owned(),
        origin: "https://agentic-org.internal".to_owned(),
        active_origin: "https://agentic-org.internal".to_owned(),
        loopback_ip: Some("127.0.0.2".to_owned()),
        dns_port: Some(15352),
        dns_running: enabled,
        redirect_http_active: enabled,
        redirect_legacy_port: None,
        ca_fingerprint: None,
        leaf_fingerprint: None,
        os_dns_configured: enabled,
        os_socket_activation_installed: enabled,
        os_socket_activation_active: enabled,
        os_ca_trusted: enabled,
        bridge_socket_present: enabled,
        headless_fallback_command: None,
        pending: false,
        last_error: None,
        issues: Vec::new(),
    };

    // Already enabled: never prompts or invokes enable_fn.
    let mut out = Vec::new();
    let mut notice_out = Vec::new();
    let result = run_local_domain_step_with(
        DomainStepTarget {
            instance_name: None,
            action: LocalDomainAction::Prompt,
            loopback_origin: "http://127.0.0.1:7420",
        },
        Some(view(true)),
        |_, _| panic!("must not prompt when already enabled"),
        || panic!("must not enable when already enabled"),
        &mut out,
        &mut notice_out,
    );
    assert_eq!(result.as_deref(), Some("https://agentic-org.internal"));
    assert!(String::from_utf8(out)
        .unwrap()
        .contains("https://agentic-org.internal (enabled)"));
    assert!(notice_out.is_empty());

    // Interactive prompt choosing loopback HTTP skips elevation cleanly.
    let mut out = Vec::new();
    let mut notice_out = Vec::new();
    let result = run_local_domain_step_with(
        DomainStepTarget {
            instance_name: None,
            action: LocalDomainAction::Prompt,
            loopback_origin: "http://127.0.0.1:7420",
        },
        Some(view(false)),
        |domain_origin, fallback| {
            assert_eq!(domain_origin, "https://agentic-org.internal");
            assert_eq!(fallback, "http://127.0.0.1:7420");
            WizardChoice::UseLoopback
        },
        || panic!("must not enable when user chose loopback"),
        &mut out,
        &mut notice_out,
    );
    assert!(result.is_none());
    let skipped = String::from_utf8(out).unwrap();
    assert!(skipped.contains("using http://127.0.0.1:7420"));
    assert!(skipped.contains("agentic-org domain enable"));
    assert!(notice_out.is_empty());

    // Interactive prompt cancelled falls back to loopback HTTP cleanly.
    let mut out = Vec::new();
    let mut notice_out = Vec::new();
    let result = run_local_domain_step_with(
        DomainStepTarget {
            instance_name: Some("lab"),
            action: LocalDomainAction::Prompt,
            loopback_origin: "http://127.0.0.1:7421",
        },
        None,
        |domain_origin, fallback| {
            assert_eq!(domain_origin, "https://lab.agentic-org.internal");
            assert_eq!(fallback, "http://127.0.0.1:7421");
            WizardChoice::Cancelled
        },
        || panic!("must not enable when prompt cancelled"),
        &mut out,
        &mut notice_out,
    );
    assert!(result.is_none());
    let cancelled = String::from_utf8(out).unwrap();
    assert!(cancelled.contains("prompt cancelled"));
    assert!(cancelled.contains("agentic-org domain enable --name lab"));

    // Interactive prompt choosing https://<domain> prints reassurance notice before enabling.
    let mut out = Vec::new();
    let mut notice_out = Vec::new();
    let result = run_local_domain_step_with(
        DomainStepTarget {
            instance_name: None,
            action: LocalDomainAction::Prompt,
            loopback_origin: "http://127.0.0.1:7420",
        },
        Some(view(false)),
        |_, _| WizardChoice::EnableLocalDomain,
        || Ok(view(true)),
        &mut out,
        &mut notice_out,
    );
    assert_eq!(result.as_deref(), Some("https://agentic-org.internal"));
    let notice_text = String::from_utf8(notice_out).unwrap();
    assert!(notice_text.contains("https://agentic-org.internal"));
    assert!(notice_text.contains("never sees your password"));
    assert!(notice_text.contains("Settings -> Domains"));

    // `--local-domain` (`LocalDomainAction::Enable`) skips interactive prompt, prints notice,
    // and handles cancelled OS admin prompt non-fatally (with `--name` for named instances).
    let mut out = Vec::new();
    let mut notice_out = Vec::new();
    run_local_domain_step_with(
        DomainStepTarget {
            instance_name: Some("lab"),
            action: LocalDomainAction::Enable,
            loopback_origin: "http://127.0.0.1:7421",
        },
        None,
        |_, _| panic!("--local-domain must not show interactive wizard prompt"),
        || Err(HostCliError::cancelled()),
        &mut out,
        &mut notice_out,
    );
    let cancelled_text = String::from_utf8(out).unwrap();
    assert!(cancelled_text.contains("admin prompt cancelled"));
    assert!(cancelled_text.contains("agentic-org domain enable --name lab"));
    let notice_text = String::from_utf8(notice_out).unwrap();
    assert!(notice_text.contains("https://lab.agentic-org.internal"));
    assert!(notice_text.contains("agentic-org domain disable --name lab"));

    // Runtime error and untrusted domain/name ANSI escapes: sanitized on both out and notice_out.
    let mut out = Vec::new();
    let mut notice_out = Vec::new();
    let mut dirty = view(false);
    dirty.domain = "lab\x1b[31m.agentic-org.internal".to_owned();
    run_local_domain_step_with(
        DomainStepTarget {
            instance_name: Some("lab\x1b[31m"),
            action: LocalDomainAction::Enable,
            loopback_origin: "http://127.0.0.1:7420",
        },
        Some(dirty),
        |_, _| panic!("must not prompt"),
        || Err(HostCliError::runtime("boom \x1b[31mred\x1b[0m")),
        &mut out,
        &mut notice_out,
    );
    let text = String::from_utf8(out).unwrap();
    let notice_text = String::from_utf8(notice_out).unwrap();
    assert!(
        !text.contains('\x1b'),
        "ANSI escape must be stripped from out: {text:?}"
    );
    assert!(
        !notice_text.contains('\x1b'),
        "ANSI escape must be stripped from notice_out: {notice_text:?}"
    );
    assert!(text.contains("boom"));

    // Headless fallback view surfaces copyable sudo command.
    let mut out = Vec::new();
    let mut notice_out = Vec::new();
    let mut headless = view(false);
    headless.headless_fallback_command =
        Some("sudo /usr/local/bin/agentic-org domain enable".into());
    run_local_domain_step_with(
        DomainStepTarget {
            instance_name: None,
            action: LocalDomainAction::Enable,
            loopback_origin: "http://127.0.0.1:7420",
        },
        Some(view(false)),
        |_, _| panic!("must not prompt"),
        || Ok(headless),
        &mut out,
        &mut notice_out,
    );
    assert!(String::from_utf8(out)
        .unwrap()
        .contains("sudo /usr/local/bin/agentic-org domain enable"));
}

#[test]
fn remote_bind_accept_satellites_and_browser_open_flags_validate_strictly() {
    use super::run::{should_auto_open_browser, try_open_browser_with};

    let allow = || Ok(());
    for bad in [
        &["--remote", "--bind", "0.0.0.0:7420"][..],
        &["--remote", "--port", "7420"],
        &["--bind", "0.0.0.0:7420", "--port", "7420"],
        &["--bind", "0.0.0.0:0"],
        &["--bind", "not-an-addr"],
        &["--origin", "https://hq.example.com:7420"],
        &["--remote", "--origin", "http://hq.example.com:7420"],
        &["--tls-cert", "/tmp/c.pem", "--tls-key", "/tmp/k.pem"],
        &["--remote", "--tls-cert", "/tmp/c.pem"],
        &["--remote", "--tls-key", "/tmp/k.pem"],
        &["--accept-satellites", "--federation-bind", "0.0.0.0:7443"],
        &["--non-interactive", "--config", "/tmp/x.json", "--remote"],
        &[
            "--non-interactive",
            "--config",
            "/tmp/x.json",
            "--accept-satellites",
        ],
        &["--non-interactive", "--config", "/tmp/x.json", "--no-open"],
    ] {
        let err = run_as(&args(bad), allow, false, &mut Vec::new()).unwrap_err();
        assert!(matches!(err, SetupError::Usage(_)), "{bad:?}: {err:?}");
    }

    assert!(should_auto_open_browser(true, false, true));
    assert!(!should_auto_open_browser(true, true, true));
    assert!(!should_auto_open_browser(false, false, true));
    assert!(!should_auto_open_browser(true, false, false));

    assert!(super::run::is_local_loopback_or_internal_origin(
        "http://127.0.0.1:7420"
    ));
    assert!(super::run::is_local_loopback_or_internal_origin(
        "https://agentic-org.internal"
    ));
    assert!(super::run::is_local_loopback_or_internal_origin(
        "https://lab.agentic-org.internal"
    ));
    assert!(!super::run::is_local_loopback_or_internal_origin(
        "https://100.64.54.90:7420"
    ));

    let mut out = Vec::new();
    try_open_browser_with("https://agentic-org.internal", |_| Ok(()), &mut out);
    assert!(String::from_utf8(out)
        .unwrap()
        .contains("Opened https://agentic-org.internal"));

    let mut out = Vec::new();
    try_open_browser_with(
        "https://agentic-org.internal",
        |_| Err("no display \x1b[31merr\x1b[0m".to_owned()),
        &mut out,
    );
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains('\x1b'));
    assert!(text.contains("Open https://agentic-org.internal manually"));
    assert!(HELP.contains("--remote"));
    assert!(HELP.contains("--accept-satellites"));
    assert!(HELP.contains("--no-open"));
}
