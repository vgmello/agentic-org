//! Unit tests for `org_platform_host::local_ingress` covering Linux systemd/NM/Firefox/`/proc`,
//! macOS resolver/LaunchDaemon plists, validation, and the refusing adapter on every target.

use std::path::{Path, PathBuf};

use super::refused;
use super::render::{
    is_resolv_conf_stub_mode, merge_firefox_policies_json, parse_proc_net_tcp_conflicts,
    parse_systemd_major_version, remove_from_firefox_policies_json, render_linux_dns_link_service,
    render_linux_nm_unmanaged_conf, render_linux_service_unit, render_linux_socket_unit,
    render_macos_boot_plist, render_macos_resolver, render_macos_socket_plist,
    validate_public_ca_pem, LINUX_FIREFOX_CA_PATH, MACOS_SOCKET_PLIST_PATH,
};
use super::types::{InstallSpec, PlatformError, UninstallSpec};

fn sample_spec() -> InstallSpec {
    InstallSpec {
        ca_cert_pem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n".to_owned(),
        target_user: "alice".to_owned(),
        target_group: "alice".to_owned(),
        agentic_org_bin: PathBuf::from("/usr/local/bin/agentic-org"),
        bridge_socket_path: PathBuf::from("/run/user/1000/agentic-org/local-ingress.sock"),
    }
}

#[test]
fn linux_systemd_units_match_verified_ubuntu_26_04_contract() {
    let dns = render_linux_dns_link_service();
    assert!(dns.contains("Type=oneshot"));
    assert!(dns.contains("RemainAfterExit=yes"));
    assert!(dns.contains("After=systemd-resolved.service"));
    assert!(dns.contains("agentic-dns0"));
    assert!(dns.contains("169.254.74.20/32"));
    assert!(dns.contains("resolvectl dns agentic-dns0 127.0.0.2:5353"));
    assert!(dns.contains("resolvectl domain agentic-dns0 ~agentic-org.internal"));
    assert!(dns.contains("resolvectl default-route agentic-dns0 false"));

    let nm = render_linux_nm_unmanaged_conf();
    assert!(nm.contains("[keyfile]"));
    assert!(nm.contains("unmanaged-devices=interface-name:agentic-dns0"));

    let sock = render_linux_socket_unit();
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
}

#[test]
fn macos_plists_serialize_lo0_alias_before_bootstrapping_socket_plist_outside_launchdaemons() {
    let resolver = render_macos_resolver();
    assert_eq!(resolver, "nameserver 127.0.0.2\nport 5353\n");

    let boot = render_macos_boot_plist();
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
    assert!(sock.contains("<key>https</key>"));
    assert!(sock.contains("<key>http</key>"));
    assert!(sock.contains("<string>127.0.0.2</string>"));
    assert!(sock.contains("<string>443</string>"));
    assert!(sock.contains("<string>80</string>"));
    assert!(sock.contains("<string>_fd-holder</string>"));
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

    let conflicts_inactive = parse_proc_net_tcp_conflicts(tcp4, tcp6, false);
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
    let conflicts_active = parse_proc_net_tcp_conflicts(tcp4, tcp6, true);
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
}

#[test]
fn refusing_adapter_always_fails_closed_with_unsupported() {
    assert!(matches!(
        refused::preflight(),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::install(&sample_spec()),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::uninstall(&UninstallSpec {
            bridge_socket_path: PathBuf::from("/tmp/x.sock"),
        }),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::status(Path::new("/tmp/x.sock")),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::check_port_conflicts(),
        Err(PlatformError::Unsupported(_))
    ));
    assert!(matches!(
        refused::adopt_activated_listeners(),
        Err(PlatformError::Unsupported(_))
    ));
}
