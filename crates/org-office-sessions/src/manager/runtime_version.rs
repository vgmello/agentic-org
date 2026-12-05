//! Launch-time tested-version gate (`TASK-333.1`): an installed runtime whose version the
//! adapter definitely reports as outside its tested range is refused before launch.
//! Unknown or unparsable versions are not refused here; the session handshake still checks.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use org_agent_runtime::{AgentRuntime, Probe, ProbeContext, ProbeOutput, ProbeResult, ProbeRun};
use org_proto::{ApiError, ErrorCode};

const MAX_OUTPUT_BYTES: u64 = 64 * 1024;
const POLL_STEP: Duration = Duration::from_millis(10);

/// Runs the adapter's version probe against `binary` and refuses a definite out-of-range
/// version with one error naming the installed and tested versions.
pub(super) fn ensure_tested_runtime_version(
    adapter: &dyn AgentRuntime,
    binary: &Path,
) -> Result<(), ApiError> {
    let caps = adapter.capabilities();
    if !caps.enforces_tested_versions {
        return Ok(());
    }
    let ctx = ProbeContext::new(binary.to_path_buf());
    let Some(ProbeRun::OneShot(plan)) = adapter.plan_probe(Probe::Version, &ctx) else {
        return Ok(());
    };
    // A version probe needs no authority or home: only the office's PATH (so an
    // `#!/usr/bin/env node` CLI can start) and the adapter's own env additions.
    let mut cmd = Command::new(&plan.program);
    cmd.args(&plan.args).env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (name, value) in &plan.env_add {
        cmd.env(name.as_str(), value);
    }
    let Ok(mut child) = cmd.spawn() else {
        return Ok(());
    };
    let deadline = Instant::now() + Duration::from_millis(plan.timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL_STEP),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let Some(status) = status else {
        return Ok(());
    };
    let mut stdout = Vec::new();
    if let Some(out) = child.stdout.take() {
        let _ = out.take(MAX_OUTPUT_BYTES).read_to_end(&mut stdout);
    }
    let output = ProbeOutput::new(stdout, Vec::new(), status.code());
    if let ProbeResult::Version {
        raw,
        in_tested_range: Some(false),
    } = adapter.parse_probe(Probe::Version, &output)
    {
        let range = caps.tested_versions;
        let installed: String = org_redact::redact_text(&raw, &[])
            .chars()
            .take(64)
            .collect();
        return Err(ApiError::new(
            ErrorCode::Unavailable,
            format!(
                "installed {} version `{installed}` is outside the tested range {}..={}; install a tested version",
                adapter.id().as_str(),
                range.min,
                range.max
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use org_agent_runtime_claude::ClaudeRuntime;
    use org_agent_runtime_codex::CodexRuntime;

    use super::*;

    fn fake_cli(dir: &Path, version: &str) -> std::path::PathBuf {
        let fake = dir.join("cli");
        std::fs::write(&fake, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        fake
    }

    #[test]
    fn an_out_of_range_codex_still_launches() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_cli(dir.path(), "codex-cli 9.9.9");
        ensure_tested_runtime_version(&CodexRuntime::new(), &fake).unwrap();
    }

    #[test]
    fn an_out_of_range_installed_version_is_refused_before_launch() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_cli(dir.path(), "9.9.9 (Claude Code)");
        let err = ensure_tested_runtime_version(&ClaudeRuntime::new(), &fake).unwrap_err();
        assert_eq!(err.code, ErrorCode::Unavailable);
        assert!(err.message.contains("9.9.9"), "{}", err.message);
        assert!(err.message.contains("2.1.330..=2.1.334"), "{}", err.message);
    }
}
