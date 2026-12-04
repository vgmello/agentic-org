//! Unit tests for `org_platform_host::local_ingress` covering Linux systemd/NM/Firefox/`/proc`,
//! macOS resolver/LaunchDaemon plists, single-OS-user ownership checks, validation, and the
//! refusing adapter on every target (ADR-0047).

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use super::refused;
use super::render::{
    format_headless_fallback_command, is_resolv_conf_stub_mode, merge_firefox_policies_json,
    parse_linux_service_user, parse_macos_lsof_conflicts, parse_macos_plist_user,
    parse_macos_resolver_ip_port, parse_proc_net_tcp_conflicts, parse_systemd_major_version,
    pem_cert_sha1_hex, remove_from_firefox_policies_json, render_linux_dns_link_service,
    render_linux_nm_unmanaged_conf, render_linux_service_unit, render_linux_socket_unit,
    render_macos_boot_plist, render_macos_resolver, render_macos_socket_plist, sha1_digest,
    validate_public_ca_pem, validate_target, validate_uninstall_spec, LINUX_DNS_LINK,
    LINUX_DNS_LINK_CIDR, LINUX_FIREFOX_CA_PATH, LINUX_SOCKET_UNIT, MACHINE_LOOPBACK_IP,
    MACOS_SOCKET_PLIST_PATH,
};
use super::spec_file::{read_verified_root_spec, TempSpecFile};
use super::types::{InstallSpec, LocalIngressTarget, PlatformError, RootApplySpec, UninstallSpec};

fn sample_spec() -> InstallSpec {
    InstallSpec {
        ca_cert_pem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n".to_owned(),
        target_user: "alice".to_owned(),
        target_group: "alice".to_owned(),
        agentic_org_bin: PathBuf::from("/usr/local/bin/agentic-org"),
        state_dir: PathBuf::from("/home/alice/.local/share/agentic-org/local-ingress"),
        domain: "agentic-org.internal".to_owned(),
        loopback_ip: MACHINE_LOOPBACK_IP,
        dns_port: 15352,
    }
}

#[test]
fn linux_systemd_units_match_shared_machine_router_contract() {
    let target = LocalIngressTarget::machine_default();
    let dns = render_linux_dns_link_service(&target);
    assert!(dns.contains("Type=oneshot"));
    assert!(dns.contains("RemainAfterExit=yes"));
    assert!(dns.contains("After=systemd-resolved.service"));
    assert!(dns.contains(LINUX_DNS_LINK));
    assert!(dns.contains(LINUX_DNS_LINK_CIDR));
    assert!(dns.contains("resolvectl dns agentic-dns0 127.0.0.2:15352"));
    assert!(dns.contains("resolvectl domain agentic-dns0 ~agentic-org.internal"));
    assert!(dns.contains("resolvectl default-route agentic-dns0 false"));

    let nm = render_linux_nm_unmanaged_conf();
    assert!(nm.contains("[keyfile]"));
    assert!(nm.contains("unmanaged-devices=interface-name:agentic-dns0"));

    let sock = render_linux_socket_unit(&target);
    assert!(sock.contains("ListenStream=127.0.0.2:443"));
    assert!(sock.contains("ListenStream=127.0.0.2:80"));
    assert!(sock.contains("ListenDatagram=127.0.0.2:15352"));
    assert!(sock.contains("FreeBind=no"));
    assert!(sock.contains("NoDelay=true"));
    assert!(
        !sock.contains("BindToDevice"),
        "must NEVER set BindToDevice=lo"
    );

    let svc = render_linux_service_unit(&sample_spec()).unwrap();
    assert!(svc.contains("Type=simple"));
    assert!(svc.contains(&format!("Requires={LINUX_SOCKET_UNIT}")));
    assert!(svc.contains("User=alice"));
    assert!(svc.contains("Group=alice"));
    assert!(svc.contains("domain _router --state-dir"));
    assert!(svc.contains("Restart=on-failure"));
    assert_eq!(parse_linux_service_user(&svc).as_deref(), Some("alice"));
}

#[test]
fn macos_plists_serialize_lo0_alias_and_activate_https_http_and_udp_dns() {
    let target = LocalIngressTarget::machine_default();
    let resolver = render_macos_resolver(&target);
    assert_eq!(resolver, "nameserver 127.0.0.2\nport 15352\n");

    let boot = render_macos_boot_plist(&target);
    let alias_pos = boot
        .find("ifconfig lo0 alias 127.0.0.2 up")
        .expect("lo0 alias");
    let bootstrap_pos = boot.find("launchctl bootstrap system").expect("bootstrap");
    assert!(
        alias_pos < bootstrap_pos,
        "lo0 alias must precede launchctl bootstrap"
    );
    assert!(boot.contains(MACOS_SOCKET_PLIST_PATH));

    let sock = render_macos_socket_plist(&sample_spec()).unwrap();
    assert!(sock.contains("<key>KeepAlive</key>"));
    assert!(sock.contains("<key>SuccessfulExit</key>"));
    assert!(sock.contains("<false/>"));
    assert!(sock.contains("<key>https</key>"));
    assert!(sock.contains("<key>http</key>"));
    assert!(sock.contains("<key>dns</key>"));
    assert!(sock.contains("<string>dgram</string>"));
    assert!(sock.contains("<string>127.0.0.2</string>"));
    assert!(sock.contains("<string>443</string>"));
    assert!(sock.contains("<string>80</string>"));
    assert!(sock.contains("<string>15352</string>"));
    assert!(sock.contains("<string>_router</string>"));
    assert!(sock.contains("<string>--state-dir</string>"));
    assert_eq!(parse_macos_plist_user(&sock).as_deref(), Some("alice"));
}

#[test]
fn firefox_policies_json_merge_and_removal_preserve_unrelated_policies() {
    let existing = r#"{
  "policies": {
    "DisableTelemetry": true,
    "Certificates": {
      "ImportEnterpriseRoots": true,
      "Install": ["/etc/corp-ca.pem"]
    }
  }
}"#;
    let merged = merge_firefox_policies_json(Some(existing), LINUX_FIREFOX_CA_PATH).unwrap();
    let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
    assert_eq!(v["policies"]["DisableTelemetry"], true);
    assert_eq!(v["policies"]["Certificates"]["ImportEnterpriseRoots"], true);
    let installs = v["policies"]["Certificates"]["Install"].as_array().unwrap();
    assert_eq!(installs.len(), 2);
    assert_eq!(installs[0], "/etc/corp-ca.pem");
    assert_eq!(installs[1], LINUX_FIREFOX_CA_PATH);

    // Idempotent second merge does not duplicate.
    let merged_again = merge_firefox_policies_json(Some(&merged), LINUX_FIREFOX_CA_PATH).unwrap();
    let v2: serde_json::Value = serde_json::from_str(&merged_again).unwrap();
    assert_eq!(
        v2["policies"]["Certificates"]["Install"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Surgical removal keeps corp cert and unrelated keys intact.
    let removed = remove_from_firefox_policies_json(&merged, LINUX_FIREFOX_CA_PATH)
        .unwrap()
        .expect("should report update");
    let v3: serde_json::Value = serde_json::from_str(&removed).unwrap();
    assert_eq!(v3["policies"]["DisableTelemetry"], true);
    assert_eq!(
        v3["policies"]["Certificates"]["ImportEnterpriseRoots"],
        true
    );
    assert_eq!(
        v3["policies"]["Certificates"]["Install"],
        serde_json::json!(["/etc/corp-ca.pem"])
    );

    // Malformed existing JSON refuses rather than clobbering.
    assert!(merge_firefox_policies_json(Some("{not-json"), LINUX_FIREFOX_CA_PATH).is_err());
}

#[test]
fn proc_net_tcp_parser_detects_wildcard_and_respects_own_socket_state() {
    let tcp4 = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 00000000:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 100\n\
   1: 0200007F:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 101\n\
   2: 0100007F:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 102\n\
   3: 00000000:0050 00000000:0000 01 00000000:00000000 00:00000000 00000000     0        0 103\n";
    let tcp6 = "\
  sl  local_address                         remote_address                        st\n\
   0: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A\n";

    let conflicts_inactive = parse_proc_net_tcp_conflicts(tcp4, tcp6, MACHINE_LOOPBACK_IP, false);
    assert_eq!(conflicts_inactive.len(), 3);
    assert!(conflicts_inactive
        .iter()
        .any(|c| c.port == 443 && c.address == "0.0.0.0:443"));
    assert!(conflicts_inactive
        .iter()
        .any(|c| c.port == 80 && c.address == "127.0.0.2:80"));
    assert!(conflicts_inactive
        .iter()
        .any(|c| c.port == 80 && c.address == "[::]:80"));

    // When own socket unit is active, 127.0.0.2:80 is ours, while wildcards STILL conflict.
    let conflicts_active = parse_proc_net_tcp_conflicts(tcp4, tcp6, MACHINE_LOOPBACK_IP, true);
    assert_eq!(conflicts_active.len(), 2);
}

#[test]
fn systemd_version_resolv_conf_and_pem_validation_fail_closed() {
    assert_eq!(
        parse_systemd_major_version("systemd 259 (259-1ubuntu1)\n+PAM"),
        Some(259)
    );
    assert_eq!(
        parse_systemd_major_version("systemd 245 (245.4)"),
        Some(245)
    );
    assert_eq!(parse_systemd_major_version("not systemd"), None);

    assert!(is_resolv_conf_stub_mode(
        Some("../run/systemd/resolve/stub-resolv.conf"),
        ""
    ));
    assert!(is_resolv_conf_stub_mode(
        None,
        "# comment\nnameserver 127.0.0.53\n"
    ));
    assert!(!is_resolv_conf_stub_mode(None, "nameserver 8.8.8.8\n"));

    assert!(validate_public_ca_pem("-----BEGIN PRIVATE KEY-----\n...").is_err());
    assert!(validate_public_ca_pem("not a cert").is_err());
    let mut bad_spec = sample_spec();
    bad_spec.target_user = "alice\nExecStart=/bin/sh".to_owned();
    assert!(render_linux_service_unit(&bad_spec).is_err());
    bad_spec.target_user = "-p".to_owned();
    assert!(render_linux_service_unit(&bad_spec).is_err());
    bad_spec.target_user = ".hidden".to_owned();
    assert!(render_linux_service_unit(&bad_spec).is_err());
}

#[test]
fn refusing_adapter_always_fails_closed_with_unsupported() {
    let target = LocalIngressTarget::machine_default();
    assert!(matches!(
        refused::preflight(&target),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::install(&sample_spec()),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::uninstall(&UninstallSpec {
            state_dir: PathBuf::from("/home/alice/.local/share/agentic-org/local-ingress"),
            domain: "agentic-org.internal".to_owned(),
            loopback_ip: MACHINE_LOOPBACK_IP,
        }),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::status(&target, Path::new("/home/alice/local-ingress")),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::check_port_conflicts(&target),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::adopt_activated_listeners(),
        Err(PlatformError::Unsupported(_))
    ));
}

#[test]
fn macos_lsof_parser_ignores_wildcards_and_detects_dedicated_loopback_conflicts() {
    let lsof = "\
p123\n\
cIPNExtension\n\
f5\n\
n*:443\n\
p456\n\
cControl Center\n\
f7\n\
n127.0.0.2:80\n\
p789\n\
cnginx\n\
f9\n\
n[::]:80\n\
f10\n\
n127.0.0.1:443\n";
    let inactive = parse_macos_lsof_conflicts(lsof, MACHINE_LOOPBACK_IP, false);
    assert_eq!(inactive.len(), 1);
    assert!(inactive.iter().any(|c| c.port == 80
        && c.address == "127.0.0.2:80"
        && c.detail.contains("Control Center")));

    let active = parse_macos_lsof_conflicts(lsof, MACHINE_LOOPBACK_IP, true);
    assert!(active.is_empty());
}

#[test]
fn pem_cert_sha1_and_headless_fallback_command_format_strictly() {
    // FIPS 180-4 vector: SHA-1("abc") = A9993E364706816ABA3E25717850C26C9CD0D89D.
    let digest = sha1_digest(b"abc");
    let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    assert_eq!(hex, "A9993E364706816ABA3E25717850C26C9CD0D89D");

    // Base64("abc") == "YWJj"
    let pem = "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n";
    assert_eq!(
        pem_cert_sha1_hex(pem).as_deref(),
        Some("A9993E364706816ABA3E25717850C26C9CD0D89D")
    );
    assert!(pem_cert_sha1_hex("not a pem").is_none());

    let bin = Path::new("/usr/local/bin/agentic-org");
    assert_eq!(
        format_headless_fallback_command(bin, "enable"),
        "sudo /usr/local/bin/agentic-org domain enable"
    );
    assert_eq!(
        format_headless_fallback_command(bin, "uninstall-router"),
        "sudo /usr/local/bin/agentic-org domain uninstall-router"
    );
}

#[test]
fn spec_file_enforces_strict_permissions_and_rejects_traversal_and_shared_tmp() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let state_dir = tmp.path().join("local-ingress-0700");
    fs::create_dir(&state_dir).unwrap();
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

    let mut install = sample_spec();
    install.state_dir = state_dir.clone();
    let spec = RootApplySpec::Install(install);

    // TempSpecFile writes a 0600 regular file inside the private 0700 state_dir (never /tmp) and
    // `read_verified_root_spec` accepts it cleanly.
    let spec_file = TempSpecFile::write(&spec).unwrap();
    assert_eq!(spec_file.path().parent(), Some(state_dir.as_path()));
    let mode = fs::symlink_metadata(spec_file.path())
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode, 0o600);
    assert_eq!(read_verified_root_spec(spec_file.path()).unwrap(), spec);

    // Loose file permissions (0640) must fail closed.
    fs::set_permissions(spec_file.path(), fs::Permissions::from_mode(0o640)).unwrap();
    assert!(read_verified_root_spec(spec_file.path()).is_err());
    fs::set_permissions(spec_file.path(), fs::Permissions::from_mode(0o600)).unwrap();

    // Symlink spec file must fail closed.
    let link_spec = state_dir.join("link.json");
    std::os::unix::fs::symlink(spec_file.path(), &link_spec).unwrap();
    assert!(read_verified_root_spec(&link_spec).is_err());

    // Loose parent dir (0755) must fail closed.
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(read_verified_root_spec(spec_file.path()).is_err());
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

    // Traversal `..` and shared `/tmp` dir must fail closed.
    assert!(read_verified_root_spec(&state_dir.join("../local-ingress-0700/spec.json")).is_err());
    let mut bad_tmp = sample_spec();
    bad_tmp.state_dir = PathBuf::from("/tmp");
    assert!(TempSpecFile::write(&RootApplySpec::Install(bad_tmp)).is_err());
}

#[test]
fn target_and_uninstall_validation_enforce_machine_loopback_and_base_domain() {
    assert!(validate_target(&LocalIngressTarget::machine_default()).is_ok());
    // Phase 2 v2 base domain format is accepted.
    assert!(validate_target(&LocalIngressTarget {
        domain: "a2b3c4d5e6f7g2h3.local.agenticorghq.com".to_owned(),
        loopback_ip: MACHINE_LOOPBACK_IP,
        dns_port: 15352,
    })
    .is_ok());

    // Wrong IP, zero DNS port, or invalid base domain fail closed.
    for bad in [
        LocalIngressTarget {
            domain: "agentic-org.internal".to_owned(),
            loopback_ip: Ipv4Addr::new(127, 0, 0, 3),
            dns_port: 15352,
        },
        LocalIngressTarget {
            domain: "agentic-org.internal".to_owned(),
            loopback_ip: MACHINE_LOOPBACK_IP,
            dns_port: 0,
        },
        LocalIngressTarget {
            domain: "lab.agentic-org.internal".to_owned(),
            loopback_ip: MACHINE_LOOPBACK_IP,
            dns_port: 15352,
        },
        LocalIngressTarget {
            domain: "short.local.agenticorghq.com".to_owned(),
            loopback_ip: MACHINE_LOOPBACK_IP,
            dns_port: 15352,
        },
    ] {
        assert!(validate_target(&bad).is_err(), "must reject {bad:?}");
    }

    assert!(validate_uninstall_spec(&UninstallSpec {
        state_dir: PathBuf::from("/home/alice/.local/share/agentic-org/local-ingress"),
        domain: "agentic-org.internal".to_owned(),
        loopback_ip: MACHINE_LOOPBACK_IP,
    })
    .is_ok());
    assert!(validate_uninstall_spec(&UninstallSpec {
        state_dir: PathBuf::from("/tmp"),
        domain: "agentic-org.internal".to_owned(),
        loopback_ip: MACHINE_LOOPBACK_IP,
    })
    .is_err());

    // Strict deserialization rejects missing required fields and unknown keys.
    assert!(serde_json::from_str::<RootApplySpec>(
        r#"{"action":"uninstall","state_dir":"/home/alice/x"}"#
    )
    .is_err());
    assert!(serde_json::from_str::<RootApplySpec>(
        r#"{"action":"uninstall","state_dir":"/home/alice/x","domain":"agentic-org.internal","loopback_ip":"127.0.0.2","extra":1}"#
    )
    .is_err());

    assert_eq!(
        parse_macos_resolver_ip_port("nameserver 127.0.0.2\nport 15352\n"),
        Some((MACHINE_LOOPBACK_IP, Some(15352)))
    );
}

#[test]
fn elevation_notice_explains_one_time_machine_admin_prompt_and_commands() {
    use super::ElevationNoticeTiming;

    for timing in [
        ElevationNoticeTiming::BeforeChoice,
        ElevationNoticeTiming::DirectEnable,
    ] {
        for notice in [
            super::elevation_notice(
                "lab.agentic-org.internal",
                "agentic-org domain enable --name lab",
                "agentic-org domain disable --name lab",
                timing,
            ),
            super::refused::elevation_notice(
                "lab.agentic-org.internal",
                "agentic-org domain enable --name lab",
                "agentic-org domain disable --name lab",
                timing,
            ),
        ] {
            if timing == ElevationNoticeTiming::BeforeChoice {
                assert!(notice.starts_with("If you choose https://lab.agentic-org.internal,"));
            } else {
                assert!(!notice.starts_with("If you choose"));
            }
            assert!(notice.contains("https://lab.agentic-org.internal"));
            assert!(notice.contains("never sees your password"));
            assert!(notice.contains("agentic-org domain enable --name lab"));
            assert!(notice.contains("agentic-org domain disable --name lab"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let mac_notice = super::elevation_notice(
            "lab.agentic-org.internal",
            "agentic-org domain enable --name lab",
            "agentic-org domain disable --name lab",
            ElevationNoticeTiming::BeforeChoice,
        );
        assert!(mac_notice.contains("/etc/resolver/agentic-org.internal"));
        assert!(mac_notice.contains("Touch ID"));
        assert!(mac_notice.contains("prompts twice"));
        assert!(mac_notice.contains("only once per Mac"));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_elevation_plan_and_osascript_classification_handle_cancel_and_fallback() {
    use super::macos_elevate::{
        classify_osascript_stderr, execute_elevation_plan, plan_elevation, ElevationPlan,
        OsascriptOutcome, SudoOutcome,
    };

    assert_eq!(plan_elevation(true, true), ElevationPlan::AquaThenSudo);
    assert_eq!(plan_elevation(true, false), ElevationPlan::AquaOnly);
    assert_eq!(plan_elevation(false, true), ElevationPlan::SudoOnly);
    assert_eq!(plan_elevation(false, false), ElevationPlan::Headless);

    for cancel_stderr in [
        "execution error: User canceled. (-128)",
        "execution error: Authorization failed (-60006)",
        "execution error: SecTrustSettingsSetTrustSettings: The authorization was canceled by the user. (1)",
    ] {
        assert_eq!(
            classify_osascript_stderr(cancel_stderr),
            OsascriptOutcome::Cancelled,
            "{cancel_stderr}"
        );
    }
    assert!(matches!(
        classify_osascript_stderr(
            "execution error: An error of type -10810 has occurred. (-10810)\n"
        ),
        OsascriptOutcome::Unavailable(_)
    ));
    assert!(matches!(
        classify_osascript_stderr("execution error: launchctl bootstrap failed (1)"),
        OsascriptOutcome::Failed(_)
    ));
    assert!(matches!(
        classify_osascript_stderr(
            "execution error: SecTrustSettingsSetTrustSettings failed (-25294) (1)"
        ),
        OsascriptOutcome::Failed(_)
    ));

    assert!(matches!(
        execute_elevation_plan(
            ElevationPlan::AquaThenSudo,
            "sudo cmd".into(),
            || OsascriptOutcome::Cancelled,
            || panic!("must not invoke sudo after user cancel"),
        ),
        Err(PlatformError::ElevationCancelled)
    ));

    let err = execute_elevation_plan(
        ElevationPlan::AquaThenSudo,
        "sudo cmd".into(),
        || OsascriptOutcome::Failed("launchctl bootstrap failed".into()),
        || panic!("must not re-prompt sudo after post-elevation root failure"),
    )
    .unwrap_err();
    assert!(matches!(err, PlatformError::Failed(msg) if msg.contains("launchctl bootstrap")));

    let mut sudo_called = false;
    execute_elevation_plan(
        ElevationPlan::AquaThenSudo,
        "sudo cmd".into(),
        || OsascriptOutcome::Unavailable("failed to invoke osascript: ENOENT".into()),
        || {
            sudo_called = true;
            Ok(SudoOutcome::Success)
        },
    )
    .unwrap();
    assert!(sudo_called);

    assert!(matches!(
        execute_elevation_plan(
            ElevationPlan::AquaOnly,
            "sudo cmd".into(),
            || OsascriptOutcome::Unavailable("(-10810)".into()),
            || panic!("AquaOnly must not invoke sudo"),
        ),
        Err(PlatformError::Failed(_))
    ));

    execute_elevation_plan(
        ElevationPlan::SudoOnly,
        "sudo cmd".into(),
        || panic!("SudoOnly must not invoke osascript"),
        || Ok(SudoOutcome::Success),
    )
    .unwrap();
    assert!(matches!(
        execute_elevation_plan(
            ElevationPlan::SudoOnly,
            "sudo cmd".into(),
            || panic!("SudoOnly must not invoke osascript"),
            || Ok(SudoOutcome::Cancelled),
        ),
        Err(PlatformError::ElevationCancelled)
    ));
    assert!(matches!(
        execute_elevation_plan(
            ElevationPlan::SudoOnly,
            "sudo cmd".into(),
            || panic!("SudoOnly must not invoke osascript"),
            || Ok(SudoOutcome::Failed(1)),
        ),
        Err(PlatformError::Failed(msg)) if msg.contains("exit code 1")
    ));

    assert!(matches!(
        execute_elevation_plan(
            ElevationPlan::Headless,
            "sudo /usr/local/bin/agentic-org domain enable".into(),
            || panic!("Headless must not invoke osascript"),
            || panic!("Headless must not invoke sudo"),
        ),
        Err(PlatformError::HeadlessFallbackRequired { command, .. })
            if command == "sudo /usr/local/bin/agentic-org domain enable"
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_ca_trust_rollback_removes_fresh_pem_and_restores_previous_pem() {
    use super::macos::install_ca_pem_and_trust;

    let tmp = tempfile::tempdir().unwrap();
    let ca_path = tmp.path().join("local-ca.pem");

    // Fresh install cancel/failure: removes the newly written CA PEM cleanly.
    let err = install_ca_pem_and_trust(&ca_path, "NEW-CA-PEM", |written| {
        assert_eq!(std::fs::read_to_string(written).unwrap(), "NEW-CA-PEM");
        Err(PlatformError::ElevationCancelled)
    })
    .unwrap_err();
    assert!(matches!(err, PlatformError::ElevationCancelled));
    assert!(!ca_path.exists());

    // Success leaves the new CA PEM in place.
    install_ca_pem_and_trust(&ca_path, "OLD-TRUSTED-PEM", |_| Ok(())).unwrap();
    assert_eq!(
        std::fs::read_to_string(&ca_path).unwrap(),
        "OLD-TRUSTED-PEM"
    );

    // Re-enable cancel/failure: restores the previously trusted CA PEM instead of deleting it.
    let err = install_ca_pem_and_trust(&ca_path, "ROTATED-PEM", |written| {
        assert_eq!(std::fs::read_to_string(written).unwrap(), "ROTATED-PEM");
        Err(PlatformError::ElevationCancelled)
    })
    .unwrap_err();
    assert!(matches!(err, PlatformError::ElevationCancelled));
    assert_eq!(
        std::fs::read_to_string(&ca_path).unwrap(),
        "OLD-TRUSTED-PEM"
    );
}
