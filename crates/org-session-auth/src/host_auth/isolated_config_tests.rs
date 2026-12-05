use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use org_platform::fs::create_symlink;

use super::*;

fn make_private_dir(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn stages_host_auth_file_into_private_codex_home_and_cleans_up_on_disable_or_logout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let host_home = root.join("host-home");
    let host_codex = host_home.join(".codex");
    let host_sessions = host_codex.join("sessions");
    let agent_home = root.join("agent-home");
    make_private_dir(&host_sessions);
    make_private_dir(&agent_home);

    let host_auth = host_codex.join("auth.json");
    let host_transcript = host_sessions.join("host-private.jsonl");
    let host_config = host_codex.join("config.toml");
    fs::write(&host_auth, br#"{"tokens":{"access_token":"tok-v1"}}"#).unwrap();
    fs::set_permissions(&host_auth, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&host_transcript, b"{\"host\":true}\n").unwrap();
    fs::write(&host_config, b"model = \"host-only\"\n").unwrap();

    // 1. Host auth active: stages `auth.json` (`0600`) and creates `sessions/` (`0700`) under
    //    `<agent_home>/.codex`, copying NOTHING else from host `~/.codex`.
    let spec = prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap()
    .expect("host-auth codex-sub must set private config_dir");
    let expected_private = agent_home.join(".codex");
    assert_eq!(spec.as_str(), expected_private.to_str().unwrap());

    let private_auth = expected_private.join("auth.json");
    assert_eq!(
        fs::read(&private_auth).unwrap(),
        br#"{"tokens":{"access_token":"tok-v1"}}"#
    );
    assert_eq!(
        fs::symlink_metadata(&private_auth)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        fs::symlink_metadata(&expected_private)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert!(expected_private.join("sessions").is_dir());
    assert!(!expected_private.join("config.toml").exists());
    assert!(!expected_private
        .join("sessions/host-private.jsonl")
        .exists());

    // Simulate the agent writing a private transcript under `<agent_home>/.codex/sessions/`.
    let agent_transcript = expected_private.join("sessions/rollout-agent.jsonl");
    fs::write(&agent_transcript, b"{\"agent\":true}\n").unwrap();

    // 2. Host token rotation refreshes the private copy while leaving host sessions untouched.
    fs::write(&host_auth, br#"{"tokens":{"access_token":"tok-v2"}}"#).unwrap();
    let refreshed = prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap()
    .unwrap();
    assert_eq!(refreshed.as_str(), expected_private.to_str().unwrap());
    assert_eq!(
        fs::read(&private_auth).unwrap(),
        br#"{"tokens":{"access_token":"tok-v2"}}"#
    );
    assert_eq!(fs::read(&host_transcript).unwrap(), b"{\"host\":true}\n");

    // 3. Switching to vault/API-key auth (`allow_host_auth = false`) removes staged `auth.json`
    //    while preserving the agent's private transcript.
    let disabled = prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        false,
    )
    .unwrap();
    assert!(disabled.is_none());
    assert!(!private_auth.exists());
    assert!(agent_transcript.is_file());

    // 4. Re-stage, then simulate host logout (`~/.codex/auth.json` removed): stale private
    //    `auth.json` is deleted while `CODEX_HOME` still points at `<agent_home>/.codex`.
    prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap();
    assert!(private_auth.is_file());
    fs::remove_file(&host_auth).unwrap();
    let after_logout = prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap()
    .unwrap();
    assert_eq!(after_logout.as_str(), expected_private.to_str().unwrap());
    assert!(!private_auth.exists());
    assert!(agent_transcript.is_file());
}

#[test]
fn refuses_symlink_escapes_on_private_and_host_codex_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let host_home = root.join("host-home");
    let host_codex = host_home.join(".codex");
    let host_sessions = host_codex.join("sessions");
    make_private_dir(&host_sessions);
    fs::write(host_codex.join("auth.json"), b"{}").unwrap();

    // 1. `<agent_home>/.codex` symlinked to host `~/.codex`.
    let agent_a = root.join("agent-a");
    make_private_dir(&agent_a);
    create_symlink(&host_codex, &agent_a.join(".codex")).unwrap();
    assert!(prepare_isolated_private_config_dir(
        &agent_a,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .is_err());

    // 2. `<agent_home>/.codex/sessions` symlinked to host `~/.codex/sessions` (both enabled &
    //    disabled host-auth modes must refuse!).
    let agent_b = root.join("agent-b");
    make_private_dir(&agent_b.join(".codex"));
    create_symlink(&host_sessions, &agent_b.join(".codex/sessions")).unwrap();
    assert!(prepare_isolated_private_config_dir(
        &agent_b,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .is_err());
    assert!(prepare_isolated_private_config_dir(
        &agent_b,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        false,
    )
    .is_err());

    // 3. `<agent_home>/.codex/auth.json` symlinked to an outside target (never overwritten!).
    let agent_c = root.join("agent-c");
    make_private_dir(&agent_c.join(".codex"));
    let victim = root.join("victim.txt");
    fs::write(&victim, b"untouched").unwrap();
    create_symlink(&victim, &agent_c.join(".codex/auth.json")).unwrap();
    assert!(prepare_isolated_private_config_dir(
        &agent_c,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .is_err());
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");

    // 4. `<agent_home>` itself is a symlink (including with trailing `/`).
    let real_d = root.join("real-d");
    make_private_dir(&real_d);
    let sym_d = root.join("sym-d");
    create_symlink(&real_d, &sym_d).unwrap();
    let sym_d_trailing = PathBuf::from(format!("{}/", sym_d.display()));
    assert!(prepare_isolated_private_config_dir(
        &sym_d_trailing,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .is_err());

    // 5. Host `~/.codex` is a symlink (live or dangling).
    let agent_e = root.join("agent-e");
    make_private_dir(&agent_e);
    let sym_host = root.join("sym-host-home");
    make_private_dir(&sym_host);
    create_symlink(&host_codex, &sym_host.join(".codex")).unwrap();
    assert!(prepare_isolated_private_config_dir(
        &agent_e,
        Some(&sym_host),
        ".codex",
        &["auth.json"],
        true,
    )
    .is_err());

    // 6. Host `~/.codex/auth.json` is a live or dangling symlink.
    let sym_file_host = root.join("sym-file-host");
    make_private_dir(&sym_file_host.join(".codex"));
    create_symlink(&victim, &sym_file_host.join(".codex/auth.json")).unwrap();
    assert!(prepare_isolated_private_config_dir(
        &agent_e,
        Some(&sym_file_host),
        ".codex",
        &["auth.json"],
        true,
    )
    .is_err());
    let dangling_host = root.join("dangling-host");
    make_private_dir(&dangling_host.join(".codex"));
    create_symlink(
        &root.join("does-not-exist"),
        &dangling_host.join(".codex/auth.json"),
    )
    .unwrap();
    assert!(prepare_isolated_private_config_dir(
        &agent_e,
        Some(&dangling_host),
        ".codex",
        &["auth.json"],
        true,
    )
    .is_err());
}

#[test]
fn refuses_unsafe_permissions_oversized_auth_non_regular_files_overlap_and_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let host_home = root.join("host-home");
    let host_codex = host_home.join(".codex");
    let agent_home = root.join("agent-home");
    make_private_dir(&host_codex);
    make_private_dir(&agent_home);

    // 1. Oversized host `auth.json` (> 256 KiB).
    let host_auth = host_codex.join("auth.json");
    fs::write(
        &host_auth,
        vec![b'x'; (MAX_HOST_AUTH_FILE_BYTES + 1) as usize],
    )
    .unwrap();
    let err = prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);

    // 2. World-writable host `auth.json` (`0666`) and world-writable host `.codex` (`0777`).
    fs::write(&host_auth, b"{}").unwrap();
    fs::set_permissions(&host_auth, fs::Permissions::from_mode(0o666)).unwrap();
    let err = prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::PermissionDenied);
    fs::set_permissions(&host_auth, fs::Permissions::from_mode(0o600)).unwrap();

    fs::set_permissions(&host_codex, fs::Permissions::from_mode(0o777)).unwrap();
    let err = prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::PermissionDenied);
    fs::set_permissions(&host_codex, fs::Permissions::from_mode(0o700)).unwrap();

    // 3. Directory where regular `auth.json` is expected.
    fs::remove_file(&host_auth).unwrap();
    make_private_dir(&host_auth);
    assert!(prepare_isolated_private_config_dir(
        &agent_home,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .is_err());
    fs::remove_dir(&host_auth).unwrap();

    // 4. Symmetrical overlap: agent home nested inside host `.codex`.
    let nested_agent = host_codex.join("nested-agent");
    make_private_dir(&nested_agent);
    let err = prepare_isolated_private_config_dir(
        &nested_agent,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);

    // 5. Path traversal and invalid subdir / credential names.
    for bad_subdir in ["", ".", "..", "../.codex", ".codex/sub", ".codex*"] {
        assert!(prepare_isolated_private_config_dir(
            &agent_home,
            Some(&host_home),
            bad_subdir,
            &["auth.json"],
            true,
        )
        .is_err());
    }
    for bad_cred in ["", "../auth.json", "/etc/passwd", "auth.json/", "*.json"] {
        assert!(prepare_isolated_private_config_dir(
            &agent_home,
            Some(&host_home),
            ".codex",
            &[bad_cred],
            true,
        )
        .is_err());
    }
}

#[test]
fn refuses_nested_symlinks_inside_sessions_and_archived_sessions_and_excessive_depth() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let host_home = root.join("host-home");
    let host_sessions_year = host_home.join(".codex/sessions/2026");
    make_private_dir(&host_sessions_year);
    fs::write(host_home.join(".codex/auth.json"), b"{}").unwrap();

    // 1. Nested directory symlink `<agent_home>/.codex/sessions/2026 -> host ~/.codex/sessions/2026`
    //    fails closed with ELOOP in both host-auth enabled and cleanup modes.
    let agent_nested = root.join("agent-nested");
    make_private_dir(&agent_nested.join(".codex/sessions"));
    create_symlink(
        &host_sessions_year,
        &agent_nested.join(".codex/sessions/2026"),
    )
    .unwrap();
    for allow_host_auth in [true, false] {
        let err = prepare_isolated_private_config_dir(
            &agent_nested,
            Some(&host_home),
            ".codex",
            &["auth.json"],
            allow_host_auth,
        )
        .unwrap_err();
        assert_eq!(
            err.raw_os_error(),
            Some(ELOOP),
            "nested sessions symlink must fail with ELOOP (allow_host_auth={allow_host_auth}): {err:?}"
        );
    }

    // 2. Nested file symlink inside `archived_sessions/` also fails closed with ELOOP.
    let agent_archived = root.join("agent-archived");
    make_private_dir(&agent_archived.join(".codex/archived_sessions/2026"));
    let victim = root.join("victim.jsonl");
    fs::write(&victim, b"{}").unwrap();
    create_symlink(
        &victim,
        &agent_archived.join(".codex/archived_sessions/2026/rollout.jsonl"),
    )
    .unwrap();
    let err = prepare_isolated_private_config_dir(
        &agent_archived,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap_err();
    assert_eq!(err.raw_os_error(), Some(ELOOP));

    // 3. Directory nesting beyond MAX_CONFIG_WALK_DEPTH fails closed with InvalidData.
    let agent_deep = root.join("agent-deep");
    let mut deep_path = agent_deep.join(".codex/sessions");
    for i in 0..=MAX_CONFIG_WALK_DEPTH {
        deep_path = deep_path.join(format!("d{i}"));
    }
    make_private_dir(&deep_path);
    let err = prepare_isolated_private_config_dir(
        &agent_deep,
        Some(&host_home),
        ".codex",
        &["auth.json"],
        true,
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
}
