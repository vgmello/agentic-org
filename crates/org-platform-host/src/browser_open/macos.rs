//! macOS default-browser opener via `/usr/bin/open`.

use std::process::{Command, Stdio};

pub(super) fn can_open_browser() -> bool {
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        return false;
    }
    Command::new("/bin/launchctl")
        .arg("managername")
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "Aqua")
        .unwrap_or(false)
}

pub(super) fn open_url(url: &str) -> Result<(), String> {
    if !can_open_browser() {
        return Err("no interactive macOS Aqua desktop session available".to_owned());
    }
    let status = Command::new("/usr/bin/open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|err| format!("failed to launch /usr/bin/open: {err}"))?;
    if !status.success() {
        return Err(format!("/usr/bin/open exited with status {status}"));
    }
    Ok(())
}
