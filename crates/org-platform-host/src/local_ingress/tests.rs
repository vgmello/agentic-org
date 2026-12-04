//! Unit tests for `org_platform_host::local_ingress` covering Linux systemd/NM/Firefox/`/proc`,
//! macOS resolver/LaunchDaemon plists, validation, and the refusing adapter on every target.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use super::refused;
use super::render::{
    format_headless_fallback_command, is_resolv_conf_stub_mode, merge_firefox_policies_json,
    parse_macos_lsof_conflicts, parse_proc_net_tcp_conflicts, parse_systemd_major_version,
    pem_cert_sha1_hex, remove_from_firefox_policies_json, render_linux_dns_link_service,
    render_linux_nm_unmanaged_conf, render_linux_service_unit, render_linux_socket_unit,
    render_macos_boot_plist, render_macos_resolver, render_macos_socket_plist, sha1_digest,
    validate_public_ca_pem, LINUX_FIREFOX_CA_PATH, MACOS_SOCKET_PLIST_PATH,
};
use super::spec_file::{read_verified_root_spec, safe_remove_bridge_socket, TempSpecFile};
use super::types::{InstallSpec, LocalIngressTarget, PlatformError, RootApplySpec, UninstallSpec};

fn sample_spec() -> InstallSpec {
    InstallSpec {
        ca_cert_pem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n".to_owned(),
        target_user: "alice".to_owned(),
        target_group: "alice".to_owned(),
        agentic_org_bin: PathBuf::from("/usr/local/bin/agentic-org"),
        bridge_socket_path: PathBuf::from("/run/user/1000/agentic-org/local-ingress.sock"),
        instance_name: None,
        domain: "agentic-org.internal".to_owned(),
        loopback_ip: Ipv4Addr::new(127, 0, 0, 2),
        dns_port: 15352,
        slot: 2,
    }
}

#[test]
fn linux_systemd_units_match_verified_ubuntu_26_04_contract() {
    let default_target = LocalIngressTarget::default_hq();
    let dns = render_linux_dns_link_service(&default_target);
    assert!(dns.contains("Type=oneshot"));
    assert!(dns.contains("RemainAfterExit=yes"));
    assert!(dns.contains("After=systemd-resolved.service"));
    assert!(dns.contains("agentic-dns2"));
    assert!(dns.contains("169.254.74.2/32"));
    assert!(dns.contains("resolvectl dns agentic-dns2 127.0.0.2:15352"));
    assert!(dns.contains("resolvectl domain agentic-dns2 ~agentic-org.internal"));
    assert!(dns.contains("resolvectl default-route agentic-dns2 false"));

    let nm = render_linux_nm_unmanaged_conf(&default_target);
    assert!(nm.contains("[keyfile]"));
    assert!(nm.contains("unmanaged-devices=interface-name:agentic-dns2"));

    let sock = render_linux_socket_unit(&default_target);
    assert!(sock.contains("ListenStream=127.0.0.2:443"));
    assert!(sock.contains("ListenStream=127.0.0.2:80"));
    assert!(sock.contains("FreeBind=no"));
    assert!(sock.contains("NoDelay=true"));
    assert!(
        !sock.contains("BindToDevice"),
        "must NEVER set BindToDevice=lo"
    );

    let svc = render_linux_service_unit(&sample_spec()).unwrap();
    assert!(svc.contains("Type=simple"));
    assert!(svc.contains("Requires=agentic-org-local-ingress.socket"));
    assert!(svc.contains("User=alice"));
    assert!(svc.contains("Group=alice"));
    assert!(svc.contains("domain _fd-holder --socket"));
    assert!(svc.contains("Restart=on-failure"));

    // Named instance slot 3 renders isolated units and slot-symmetry DNS/IP.
    let named_target = LocalIngressTarget {
        domain: "lab.agentic-org.internal".to_owned(),
        loopback_ip: Ipv4Addr::new(127, 0, 0, 3),
        dns_port: 15353,
        slot: 3,
        instance_name: Some("lab".to_owned()),
    };
    let named_dns = render_linux_dns_link_service(&named_target);
    assert!(named_dns.contains("agentic-dns3"));
    assert!(named_dns.contains("169.254.74.3/32"));
    assert!(named_dns.contains("resolvectl dns agentic-dns3 127.0.0.3:15353"));
    assert!(named_dns.contains("resolvectl domain agentic-dns3 ~lab.agentic-org.internal"));
    let named_sock = render_linux_socket_unit(&named_target);
    assert!(named_sock.contains("ListenStream=127.0.0.3:443"));
}

#[test]
fn macos_plists_serialize_lo0_alias_before_bootstrapping_socket_plist_outside_launchdaemons() {
    let default_target = LocalIngressTarget::default_hq();
    let resolver = render_macos_resolver(&default_target);
    assert_eq!(resolver, "nameserver 127.0.0.2\nport 15352\n");

    let boot = render_macos_boot_plist(&default_target);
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
    assert!(sock.contains("<string>127.0.0.2</string>"));
    assert!(sock.contains("<string>443</string>"));
    assert!(sock.contains("<string>80</string>"));
    assert!(sock.contains("<string>_fd-holder</string>"));

    // Named instance slot 3 renders isolated labels, resolver, and lo0 alias 127.0.0.3.
    let named_target = LocalIngressTarget {
        domain: "lab.agentic-org.internal".to_owned(),
        loopback_ip: Ipv4Addr::new(127, 0, 0, 3),
        dns_port: 15353,
        slot: 3,
        instance_name: Some("lab".to_owned()),
    };
    assert_eq!(
        render_macos_resolver(&named_target),
        "nameserver 127.0.0.3\nport 15353\n"
    );
    let named_boot = render_macos_boot_plist(&named_target);
    assert!(named_boot.contains("com.agentic-org.local-ingress-boot.lab"));
    assert!(named_boot.contains("ifconfig lo0 alias 127.0.0.3 up"));
    assert!(named_boot.contains("com.agentic-org.local-ingress.lab.plist"));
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
    // 0.0.0.0:443 (0x01BB) LISTEN (0A), 127.0.0.2:80 (0x0050) LISTEN (0A), 127.0.0.1:443 (non-conflicting)
    let tcp4 = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 00000000:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 100\n\
   1: 0200007F:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 101\n\
   2: 0100007F:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 102\n\
   3: 00000000:0050 00000000:0000 01 00000000:00000000 00:00000000 00000000     0        0 103\n";
    let tcp6 = "\
  sl  local_address                         remote_address                        st\n\
   0: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A\n";

    let target_ip = Ipv4Addr::new(127, 0, 0, 2);
    let conflicts_inactive = parse_proc_net_tcp_conflicts(tcp4, tcp6, target_ip, false);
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
    let conflicts_active = parse_proc_net_tcp_conflicts(tcp4, tcp6, target_ip, true);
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
    let target = LocalIngressTarget::default_hq();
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
            bridge_socket_path: PathBuf::from("/tmp/x.sock"),
            instance_name: None,
            domain: "agentic-org.internal".to_owned(),
            loopback_ip: Some(Ipv4Addr::new(127, 0, 0, 2)),
            slot: Some(2),
        }),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::status(&target, Path::new("/tmp/x.sock")),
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
    let target_ip = Ipv4Addr::new(127, 0, 0, 2);
    let inactive = parse_macos_lsof_conflicts(lsof, target_ip, false);
    assert_eq!(inactive.len(), 1);
    assert!(inactive.iter().any(|c| c.port == 80
        && c.address == "127.0.0.2:80"
        && c.detail.contains("Control Center")));

    let active = parse_macos_lsof_conflicts(lsof, target_ip, true);
    assert!(active.is_empty());

    // Another instance targeting 127.0.0.3 does NOT conflict with 127.0.0.2:80.
    let sibling = parse_macos_lsof_conflicts(lsof, Ipv4Addr::new(127, 0, 0, 3), false);
    assert!(sibling.is_empty());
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
        format_headless_fallback_command(bin, "enable", None),
        "sudo /usr/local/bin/agentic-org domain enable"
    );
    assert_eq!(
        format_headless_fallback_command(bin, "enable", Some("default")),
        "sudo /usr/local/bin/agentic-org domain enable"
    );
    assert_eq!(
        format_headless_fallback_command(bin, "disable", Some("lab")),
        "sudo /usr/local/bin/agentic-org domain disable --name lab"
    );
}

#[test]
fn spec_file_and_bridge_socket_cleanup_enforce_strict_permissions_and_reject_traversal() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let run_dir = tmp.path().join("run-0700");
    fs::create_dir(&run_dir).unwrap();
    fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o700)).unwrap();

    let sock_path = run_dir.join("local-ingress.sock");
    let mut install = sample_spec();
    install.bridge_socket_path = sock_path.clone();
    let spec = RootApplySpec::Install(install);

    // TempSpecFile writes a 0600 regular file inside the private 0700 dir (never /tmp) and
    // `read_verified_root_spec` accepts it cleanly.
    let spec_file = TempSpecFile::write(&spec).unwrap();
    assert_eq!(spec_file.path().parent(), Some(run_dir.as_path()));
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
    let link_spec = run_dir.join("link.json");
    std::os::unix::fs::symlink(spec_file.path(), &link_spec).unwrap();
    assert!(read_verified_root_spec(&link_spec).is_err());

    // Loose parent dir (0755) must fail closed.
    fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(read_verified_root_spec(spec_file.path()).is_err());
    fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o700)).unwrap();

    // Traversal `..` and shared `/tmp` dir must fail closed.
    assert!(read_verified_root_spec(&run_dir.join("../run-0700/spec.json")).is_err());
    let mut bad_tmp = sample_spec();
    bad_tmp.bridge_socket_path = PathBuf::from("/tmp/local-ingress.sock");
    assert!(TempSpecFile::write(&RootApplySpec::Install(bad_tmp)).is_err());

    drop(spec_file);

    // Bridge socket removal: rejects wrong basename, `..`, regular files, symlinks, loose parent.
    assert!(safe_remove_bridge_socket(&run_dir.join("other.sock")).is_err());
    assert!(safe_remove_bridge_socket(&run_dir.join("../run-0700/local-ingress.sock")).is_err());

    let regular = run_dir.join("local-ingress.sock");
    fs::write(&regular, b"not-a-socket").unwrap();
    assert!(safe_remove_bridge_socket(&regular).is_err());
    assert!(regular.exists());
    fs::remove_file(&regular).unwrap();

    let victim = tmp.path().join("victim");
    fs::write(&victim, b"keep").unwrap();
    std::os::unix::fs::symlink(&victim, &sock_path).unwrap();
    assert!(safe_remove_bridge_socket(&sock_path).is_err());
    assert!(victim.exists());
    fs::remove_file(&sock_path).unwrap();

    // Real Unix socket in non-root 0700 dir is safely removed (unless running tests as uid 0).
    let listener = UnixListener::bind(&sock_path).unwrap();
    drop(listener);
    if org_platform::posix::effective_uid() != 0 {
        fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(safe_remove_bridge_socket(&sock_path).is_err());
        fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o700)).unwrap();
        safe_remove_bridge_socket(&sock_path).unwrap();
        assert!(!sock_path.exists());
    }
}

#[test]
fn target_and_uninstall_validation_bind_instance_domain_slot_and_deny_unknown_fields() {
    use super::render::{
        parse_linux_socket_loopback_ip, parse_macos_resolver_ip_port, validate_target,
        validate_uninstall_spec,
    };

    // Valid default and named targets pass.
    assert!(validate_target(&LocalIngressTarget::default_hq()).is_ok());
    assert!(validate_target(&LocalIngressTarget {
        domain: "staging.agentic-org.internal".to_owned(),
        loopback_ip: Ipv4Addr::new(127, 0, 0, 4),
        dns_port: 15354,
        slot: 4,
        instance_name: Some("staging".to_owned()),
    })
    .is_ok());

    // Mismatched instance_name <-> domain <-> slot or unsafe slugs fail closed.
    for bad in [
        LocalIngressTarget {
            domain: "lab.agentic-org.internal".to_owned(),
            loopback_ip: Ipv4Addr::new(127, 0, 0, 2),
            dns_port: 15352,
            slot: 2,
            instance_name: None,
        },
        LocalIngressTarget {
            domain: "agentic-org.internal".to_owned(),
            loopback_ip: Ipv4Addr::new(127, 0, 0, 2),
            dns_port: 15352,
            slot: 2,
            instance_name: Some("lab".to_owned()),
        },
        LocalIngressTarget {
            domain: "lab.agentic-org.internal".to_owned(),
            loopback_ip: Ipv4Addr::new(127, 0, 0, 2),
            dns_port: 15352,
            slot: 2,
            instance_name: Some("lab".to_owned()),
        },
        LocalIngressTarget {
            domain: "lab.agentic-org.internal".to_owned(),
            loopback_ip: Ipv4Addr::new(127, 0, 0, 3),
            dns_port: 15353,
            slot: 3,
            instance_name: Some("bad..slug".to_owned()),
        },
    ] {
        assert!(validate_target(&bad).is_err(), "must reject {bad:?}");
    }

    // UninstallSpec accepts omitted (None, None) slot/IP for safe offline cleanup, and rejects half-pairs.
    assert!(validate_uninstall_spec(&UninstallSpec {
        bridge_socket_path: PathBuf::from("/tmp/local-ingress.sock"),
        instance_name: Some("staging".to_owned()),
        domain: "staging.agentic-org.internal".to_owned(),
        loopback_ip: None,
        slot: None,
    })
    .is_ok());
    assert!(validate_uninstall_spec(&UninstallSpec {
        bridge_socket_path: PathBuf::from("/tmp/local-ingress.sock"),
        instance_name: Some("staging".to_owned()),
        domain: "staging.agentic-org.internal".to_owned(),
        loopback_ip: Some(Ipv4Addr::new(127, 0, 0, 4)),
        slot: None,
    })
    .is_err());

    // Strict deserialization rejects missing required fields and unknown keys.
    assert!(serde_json::from_str::<RootApplySpec>(
        r#"{"action":"uninstall","bridge_socket_path":"/tmp/x.sock"}"#
    )
    .is_err());
    assert!(serde_json::from_str::<RootApplySpec>(
        r#"{"action":"uninstall","bridge_socket_path":"/tmp/x.sock","domain":"agentic-org.internal","extra":1}"#
    )
    .is_err());

    // Resolver and systemd socket parsers extract slot 4 cleanly.
    assert_eq!(
        parse_macos_resolver_ip_port("nameserver 127.0.0.4\nport 15354\n"),
        Some((Ipv4Addr::new(127, 0, 0, 4), Some(15354)))
    );
    assert_eq!(
        parse_linux_socket_loopback_ip(
            "[Socket]\nListenStream=127.0.0.4:443\nListenStream=127.0.0.4:80\n"
        ),
        Some(Ipv4Addr::new(127, 0, 0, 4))
    );
}

#[test]
fn elevation_notice_explains_one_time_admin_prompt_and_commands() {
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
            assert!(notice.contains("Settings -> Domains"));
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
        assert!(mac_notice.contains("/etc/resolver/lab.agentic-org.internal"));
        assert!(mac_notice.contains("Touch ID"));
        assert!(mac_notice.contains("prompts twice"));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_elevation_plan_and_osascript_classification_handle_cancel_and_fallback() {
    use super::macos::{
        classify_osascript_stderr, execute_elevation_plan, plan_elevation, ElevationPlan,
        OsascriptOutcome, SudoOutcome,
    };

    assert_eq!(plan_elevation(true, true), ElevationPlan::AquaThenSudo);
    assert_eq!(plan_elevation(true, false), ElevationPlan::AquaOnly);
    assert_eq!(plan_elevation(false, true), ElevationPlan::SudoOnly);
    assert_eq!(plan_elevation(false, false), ElevationPlan::Headless);

    // Every Apple cancel message (1st dialog, errAuthorizationCanceled, 2nd Keychain dialog) maps
    // to Cancelled so AquaThenSudo never falls through to sudo.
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
    // Mid-string negative OSStatus from `/usr/bin/security` followed by shell exit `(1)` is a
    // post-elevation apply failure, never `osascript` unavailability.
    assert!(matches!(
        classify_osascript_stderr(
            "execution error: SecTrustSettingsSetTrustSettings failed (-25294) (1)"
        ),
        OsascriptOutcome::Failed(_)
    ));

    // AquaThenSudo: cancel NEVER invokes sudo.
    assert!(matches!(
        execute_elevation_plan(
            ElevationPlan::AquaThenSudo,
            "sudo cmd".into(),
            || OsascriptOutcome::Cancelled,
            || panic!("must not invoke sudo after user cancel"),
        ),
        Err(PlatformError::ElevationCancelled)
    ));

    // AquaThenSudo: post-elevation _apply-root failure surfaces directly without re-prompting sudo.
    let err = execute_elevation_plan(
        ElevationPlan::AquaThenSudo,
        "sudo cmd".into(),
        || OsascriptOutcome::Failed("launchctl bootstrap failed".into()),
        || panic!("must not re-prompt sudo after post-elevation root failure"),
    )
    .unwrap_err();
    assert!(matches!(err, PlatformError::Failed(msg) if msg.contains("launchctl bootstrap")));

    // AquaThenSudo: osascript spawn/elevation unavailable falls back to TTY sudo.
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

    // AquaOnly: never invokes sudo even when osascript is unavailable.
    assert!(matches!(
        execute_elevation_plan(
            ElevationPlan::AquaOnly,
            "sudo cmd".into(),
            || OsascriptOutcome::Unavailable("(-10810)".into()),
            || panic!("AquaOnly must not invoke sudo"),
        ),
        Err(PlatformError::Failed(_))
    ));

    // SudoOnly: skips osascript and propagates Success, Cancelled, and Failed accurately.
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

    // Headless: returns HeadlessFallbackRequired with the copyable command.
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
