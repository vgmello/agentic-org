//! GNU/Linux default-browser opener via safe `xdg-open`.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use org_platform::fs::find_safe_executable_in_dirs;

pub(super) fn can_open_browser() -> bool {
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        return false;
    }
    std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

pub(super) fn open_url(url: &str) -> Result<(), String> {
    if !can_open_browser() {
        return Err("no interactive graphical desktop session available".to_owned());
    }
    let opener = find_safe_executable_in_dirs(
        [
            PathBuf::from("/usr/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/bin"),
        ],
        "xdg-open",
    )
    .ok_or_else(|| "xdg-open is not installed in standard system directories".to_owned())?;
    Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("failed to launch xdg-open: {err}"))
}
