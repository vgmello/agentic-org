use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use org_proto::sessions::EnrollmentState;

use super::*;
use crate::credentials::{CliEnrollmentDriver, CredentialVault, EnrollmentManager};

fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, body).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[test]
fn agy_pty_enrollment_runs_in_pty_wraps_token_in_vault_and_wipes_temp_dir() {
    let dir = tempfile::tempdir().unwrap();
    let probe_out = dir.path().join("probe.txt");
    let fake_agy = write_script(
        dir.path(),
        "fake-agy",
        &format!(
            r#"#!/bin/sh
if [ ! -t 0 ]; then
  echo "ERROR: stdin is not a tty" >&2
  exit 11
fi
gemini_dir=""
args="$*"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--gemini-dir" ]; then
    gemini_dir="$2"
    shift 2
    continue
  fi
  shift
done
printf 'args=%s\nauto=%s\nlegacy=%s\n' "$args" "$AGY_CLI_DISABLE_AUTO_UPDATE" "$AGY_AUTH_TOKEN" > "{probe}"
printf 'Open this link in a browser to log in with Google:\n\n'
printf '  \033[36mhttps://accounts.google.com/o/oauth2/auth?client_id=test&code_challenge=abc&state=st1\033[0m\n\n'
printf 'Then paste the authorization code, or the full URL of the page you land on, and press Enter:\n'
read -r pasted
if [ "$pasted" != "https://antigravity.google/oauth-callback?code=4/0Atest-code&state=st1" ]; then
  echo "unexpected pasted input" >&2
  exit 12
fi
mkdir -p "$gemini_dir/antigravity-cli"
printf '%s' '{{"access_token":"ya29.vault-agy-token-12345","refresh_token":"1//0g-refresh-token-67890"}}' > "$gemini_dir/antigravity-cli/antigravity-oauth-token"
exit 0
"#,
            probe = probe_out.display(),
        ),
    );

    let vault = CredentialVault::new(
        dir.path().to_path_buf(),
        "org-1",
        "office-1",
        Some([0x33u8; 32]),
    );
    let driver = Arc::new(CliEnrollmentDriver::with_agy_binary(fake_agy));
    let mgr = EnrollmentManager::with_timeout(
        vault.clone(),
        dir.path().join("enroll-tmp"),
        driver,
        Duration::from_secs(60),
    );

    let started = mgr.start("owner-1", "conn-agy", "agy").unwrap();
    assert_eq!(started.state, EnrollmentState::AwaitingCode);
    assert_eq!(
        started.auth_url.as_deref(),
        Some(
            "https://accounts.google.com/o/oauth2/auth?client_id=test&code_challenge=abc&state=st1"
        )
    );
    let enroll_dir = mgr.temp_dir_for(&started.login_id);
    assert!(enroll_dir.exists());
    assert_eq!(
        fs::metadata(&enroll_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );

    let done = mgr
        .submit_code(
            "owner-1",
            "conn-agy",
            &started.login_id,
            "https://antigravity.google/oauth-callback?code=4/0Atest-code&state=st1",
        )
        .unwrap();
    assert_eq!(done.state, EnrollmentState::Completed);
    assert!(!enroll_dir.exists(), "enrollment temp dir must be wiped");

    let probe = fs::read_to_string(&probe_out).unwrap();
    assert!(probe.contains("acp --login --disable-telemetry --gemini-dir"));
    assert!(probe.contains("--app-data-dir antigravity-cli"));
    assert!(probe.contains("auto=1"));
    assert!(probe.contains("legacy=\n"));

    let cred_path = vault.credential_path("conn-agy").unwrap();
    assert_eq!(
        fs::metadata(&cred_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let raw_on_disk = fs::read_to_string(&cred_path).unwrap();
    assert!(!raw_on_disk.contains("ya29.vault-agy-token-12345"));
    assert!(!raw_on_disk.contains("1//0g-refresh-token-67890"));

    let unwrapped = vault.load_unwrapped("conn-agy").unwrap().unwrap();
    assert_eq!(
        unwrapped.as_slice(),
        br#"{"access_token":"ya29.vault-agy-token-12345","refresh_token":"1//0g-refresh-token-67890"}"#
    );
}

#[test]
fn agy_pty_enrollment_fails_closed_redacts_pasted_code_and_never_stores_secret() {
    let dir = tempfile::tempdir().unwrap();
    let fake_agy = write_script(
        dir.path(),
        "fake-agy-fail",
        r#"#!/bin/sh
echo "  https://accounts.google.com/o/oauth2/auth?state=err1"
echo "paste:"
read -r pasted
echo "couldn't log in: bad code $pasted Authorization: Bearer sk-ant-secret-leak-999999"
exit 1
"#,
    );

    let vault = CredentialVault::new(
        dir.path().to_path_buf(),
        "org-1",
        "office-1",
        Some([0x44u8; 32]),
    );
    let mgr = EnrollmentManager::with_timeout(
        vault.clone(),
        dir.path().join("enroll-tmp"),
        Arc::new(CliEnrollmentDriver::with_agy_binary(fake_agy)),
        Duration::from_secs(60),
    );

    let secret_code = "4/0A-secret-oauth-code-should-never-appear-in-errors";
    let started = mgr.start("owner-1", "conn-fail", "google").unwrap();
    let res = mgr
        .submit_code("owner-1", "conn-fail", &started.login_id, secret_code)
        .unwrap();
    assert_eq!(res.state, EnrollmentState::Failed);
    let msg = res.message.as_deref().unwrap_or("");
    assert!(!msg.contains(secret_code), "pasted code leaked: {msg}");
    assert!(
        !msg.contains("sk-ant-secret-leak-999999"),
        "bearer token leaked: {msg}"
    );
    assert!(msg.contains("[REDACTED]"), "expected redaction in: {msg}");
    assert!(vault.load_unwrapped("conn-fail").unwrap().is_none());
    assert!(!mgr.temp_dir_for(&started.login_id).exists());
}

#[test]
fn agy_pty_enrollment_rejects_symlink_fifo_empty_oversized_and_missing_token_files() {
    let dir = tempfile::tempdir().unwrap();
    let outside_secret = dir.path().join("outside-secret");
    fs::write(&outside_secret, b"outside-host-secret").unwrap();

    let cases: &[(&str, String)] = &[
        (
            "symlink",
            format!(
                r#"#!/bin/sh
echo "  https://accounts.google.com/o/oauth2/auth?state=s"
read -r _
mkdir -p "$5/antigravity-cli"
ln -s "{}" "$5/antigravity-cli/antigravity-oauth-token"
exit 0
"#,
                outside_secret.display()
            ),
        ),
        (
            "empty",
            r#"#!/bin/sh
echo "  https://accounts.google.com/o/oauth2/auth?state=e"
read -r _
mkdir -p "$5/antigravity-cli"
: > "$5/antigravity-cli/antigravity-oauth-token"
exit 0
"#
            .to_owned(),
        ),
        (
            "oversized",
            r#"#!/bin/sh
echo "  https://accounts.google.com/o/oauth2/auth?state=o"
read -r _
mkdir -p "$5/antigravity-cli"
dd if=/dev/zero bs=1024 count=70 2>/dev/null | tr '\0' 'A' > "$5/antigravity-cli/antigravity-oauth-token"
exit 0
"#
            .to_owned(),
        ),
        (
            "fifo",
            r#"#!/bin/sh
echo "  https://accounts.google.com/o/oauth2/auth?state=f"
read -r _
mkdir -p "$5/antigravity-cli"
mkfifo "$5/antigravity-cli/antigravity-oauth-token"
exit 0
"#
            .to_owned(),
        ),
        (
            "missing",
            r#"#!/bin/sh
echo "  https://accounts.google.com/o/oauth2/auth?state=m"
read -r _
exit 0
"#
            .to_owned(),
        ),
    ];

    for (label, script) in cases {
        let case_dir = dir.path().join(label);
        fs::create_dir_all(&case_dir).unwrap();
        let bin = write_script(&case_dir, "fake-agy", script);
        let vault = CredentialVault::new(case_dir.clone(), "org-1", "office-1", Some([0x55u8; 32]));
        let mgr = EnrollmentManager::with_timeout(
            vault.clone(),
            case_dir.join("enroll-tmp"),
            Arc::new(CliEnrollmentDriver::with_agy_binary(bin)),
            Duration::from_secs(60),
        );
        let started = mgr.start("owner-1", "conn-adv", "agy").unwrap();
        let submit = mgr.submit_code("owner-1", "conn-adv", &started.login_id, "code-123");
        assert!(
            submit.is_err(),
            "case `{label}` must fail closed, got: {submit:?}"
        );
        assert!(
            vault.load_unwrapped("conn-adv").unwrap().is_none(),
            "case `{label}` must never store anything in vault"
        );
        assert!(
            !mgr.temp_dir_for(&started.login_id).exists(),
            "case `{label}` must wipe temp dir"
        );
    }
}

#[test]
fn agy_pty_enrollment_cancel_and_timeouts_terminate_and_reap_child() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("agy.pid");
    let hanging = write_script(
        dir.path(),
        "fake-agy-hang",
        &format!(
            r#"#!/bin/sh
echo "$$" > "{}"
echo "  https://accounts.google.com/o/oauth2/auth?state=hang"
sleep 30
"#,
            pid_file.display()
        ),
    );

    let vault = CredentialVault::new(
        dir.path().to_path_buf(),
        "org-1",
        "office-1",
        Some([0x66u8; 32]),
    );
    let mgr = EnrollmentManager::with_timeout(
        vault.clone(),
        dir.path().join("enroll-tmp"),
        Arc::new(CliEnrollmentDriver::with_agy_binary_and_timeouts(
            hanging,
            Duration::from_secs(5),
            Duration::from_millis(200),
        )),
        Duration::from_secs(60),
    );

    // 1. Cancel kills and reaps the live PTY child and wipes temp_dir.
    let started = mgr.start("owner-1", "conn-cancel", "agy").unwrap();
    let pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let cancelled = mgr
        .cancel("owner-1", "conn-cancel", &started.login_id)
        .unwrap();
    assert_eq!(cancelled.state, EnrollmentState::Cancelled);
    assert!(!mgr.temp_dir_for(&started.login_id).exists());
    assert!(
        !org_platform::posix::process_exists(pid),
        "cancelled agy PTY child {pid} must be terminated and reaped"
    );

    // 2. Submit timeout terminates and reaps the child and fails cleanly.
    let started2 = mgr.start("owner-1", "conn-timeout", "agy").unwrap();
    let pid2: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let timed_out = mgr
        .submit_code("owner-1", "conn-timeout", &started2.login_id, "code-slow")
        .unwrap();
    assert_eq!(timed_out.state, EnrollmentState::Failed);
    assert!(timed_out
        .message
        .as_deref()
        .unwrap_or("")
        .contains("timed out"));
    assert!(!mgr.temp_dir_for(&started2.login_id).exists());
    assert!(!org_platform::posix::process_exists(pid2));

    // 3. Start timeout (child never prints a URL) fails closed and reaps child.
    let silent = write_script(dir.path(), "fake-agy-silent", "#!/bin/sh\nsleep 30\n");
    let mgr_silent = EnrollmentManager::with_timeout(
        vault.clone(),
        dir.path().join("enroll-tmp-silent"),
        Arc::new(CliEnrollmentDriver::with_agy_binary_and_timeouts(
            silent,
            Duration::from_millis(200),
            Duration::from_millis(200),
        )),
        Duration::from_secs(60),
    );
    let err = mgr_silent
        .start("owner-1", "conn-silent", "agy")
        .unwrap_err();
    assert!(matches!(err, EnrollmentVaultError::Io(_)));

    // 4. Missing binary fails closed.
    let mgr_missing = EnrollmentManager::with_timeout(
        vault,
        dir.path().join("enroll-tmp-missing"),
        Arc::new(CliEnrollmentDriver::with_agy_binary(
            dir.path().join("does-not-exist-agy"),
        )),
        Duration::from_secs(60),
    );
    let err = mgr_missing
        .start("owner-1", "conn-missing", "agy")
        .unwrap_err();
    assert!(matches!(err, EnrollmentVaultError::Io(_)));
}

#[test]
fn multibyte_pty_error_truncation_never_panics_and_preserves_utf8() {
    let raw = format!("error: {} secret=sk-ant-1234567890", "€".repeat(120));
    let out = format_redacted_pty_error(raw.as_bytes(), &["sk-ant-1234567890"], "agy login failed");
    assert!(out.len() <= MAX_ERROR_DETAIL_BYTES);
    assert!(!out.contains("sk-ant-1234567890"));
}

#[test]
fn agy_pty_concurrent_submit_code_conflicts_without_destroying_inflight_enrollment() {
    let dir = tempfile::tempdir().unwrap();
    let ready_marker = dir.path().join("ready");
    let release_marker = dir.path().join("release");
    let fake_agy = write_script(
        dir.path(),
        "fake-agy-slow-submit",
        &format!(
            r#"#!/bin/sh
gemini_dir=""
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--gemini-dir" ]; then
    gemini_dir="$2"
    shift 2
    continue
  fi
  shift
done
echo "  https://accounts.google.com/o/oauth2/auth?state=concurrent"
read -r pasted
: > "{ready}"
i=0
while [ ! -f "{release}" ] && [ "$i" -lt 200 ]; do
  sleep 0.02
  i=$((i + 1))
done
mkdir -p "$gemini_dir/antigravity-cli"
printf '%s' '{{"access_token":"ya29.concurrent-ok"}}' > "$gemini_dir/antigravity-cli/antigravity-oauth-token"
exit 0
"#,
            ready = ready_marker.display(),
            release = release_marker.display(),
        ),
    );

    let vault = CredentialVault::new(
        dir.path().to_path_buf(),
        "org-1",
        "office-1",
        Some([0x88u8; 32]),
    );
    let mgr = Arc::new(EnrollmentManager::with_timeout(
        vault.clone(),
        dir.path().join("enroll-tmp"),
        Arc::new(CliEnrollmentDriver::with_agy_binary(fake_agy)),
        Duration::from_secs(60),
    ));

    let started = mgr.start("owner-1", "conn-conc", "agy").unwrap();
    let enroll_dir = mgr.temp_dir_for(&started.login_id);

    let mgr_t1 = Arc::clone(&mgr);
    let login_id_t1 = started.login_id.clone();
    let t1 = std::thread::spawn(move || {
        mgr_t1.submit_code("owner-1", "conn-conc", &login_id_t1, "code-first")
    });

    // Wait until thread 1's submission has reached the live PTY child.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready_marker.exists() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for first submit_code to reach PTY child"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // Concurrent second submit_code must conflict without mutating state or wiping temp_dir.
    let second = mgr.submit_code("owner-1", "conn-conc", &started.login_id, "code-second");
    assert!(
        matches!(second, Err(EnrollmentVaultError::Conflict(_))),
        "expected Conflict for concurrent submit_code, got: {second:?}"
    );
    assert!(
        enroll_dir.exists(),
        "concurrent Conflict must not wipe the in-flight temp_dir"
    );
    let polled = mgr
        .status("owner-1", "conn-conc", &started.login_id)
        .unwrap();
    assert_eq!(polled.state, EnrollmentState::AwaitingCode);

    // Release the first submission and confirm it completes cleanly and wraps the token.
    fs::write(&release_marker, b"go").unwrap();
    let first = t1.join().unwrap().unwrap();
    assert_eq!(first.state, EnrollmentState::Completed);
    assert!(!enroll_dir.exists());
    assert_eq!(
        vault
            .load_unwrapped("conn-conc")
            .unwrap()
            .unwrap()
            .as_slice(),
        br#"{"access_token":"ya29.concurrent-ok"}"#
    );
}

#[test]
fn agy_pty_runner_concurrent_submit_conflict_preserves_active_handle_for_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("agy.pid");
    let ready_marker = dir.path().join("ready");
    let fake_agy = write_script(
        dir.path(),
        "fake-agy-runner-conc",
        &format!(
            r#"#!/bin/sh
echo "$$" > "{pid}"
echo "  https://accounts.google.com/o/oauth2/auth?state=runner-conc"
read -r _
: > "{ready}"
sleep 30
"#,
            pid = pid_file.display(),
            ready = ready_marker.display(),
        ),
    );

    let temp_dir = dir.path().join("enroll-runner");
    fs::create_dir_all(&temp_dir).unwrap();
    fs::set_permissions(&temp_dir, fs::Permissions::from_mode(0o700)).unwrap();

    let runner = Arc::new(AgyPtyRunner::new(AgyBinarySource::Explicit(fake_agy)));
    let _prompt = runner.start(&temp_dir).unwrap();
    let pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    let runner_t1 = Arc::clone(&runner);
    let temp_t1 = temp_dir.clone();
    let t1 = std::thread::spawn(move || runner_t1.submit_code(&temp_t1, "code-1"));

    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready_marker.exists() {
        assert!(Instant::now() < deadline, "timed out waiting for PTY child");
        std::thread::sleep(Duration::from_millis(10));
    }

    // Direct concurrent submit_code on the runner returns Conflict AND leaves `active` intact.
    let second = runner.submit_code(&temp_dir, "code-2");
    assert!(matches!(second, Err(EnrollmentVaultError::Conflict(_))));
    assert!(
        org_platform::posix::process_exists(pid),
        "live child must remain tracked after concurrent Conflict"
    );

    // Subsequent cancel must still locate the active handle, terminate, and reap the child.
    runner.cancel(&temp_dir);
    let first = t1.join().unwrap();
    assert!(matches!(first, Err(EnrollmentVaultError::Conflict(_))));
    assert!(
        !org_platform::posix::process_exists(pid),
        "cancel must terminate and reap the live child even after a concurrent submit Conflict"
    );
}
