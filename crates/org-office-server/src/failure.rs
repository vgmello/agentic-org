//! Launch failure reporting and logging: control events, fail codes and redacted error causes.

use crate::startup::Control;
use org_office::OfficeError;
use org_office_launch::{FailCode, ServerEvent};

/// Logs why the office could not answer (to stderr, the host's log: `OfficeError`'s text has no
/// path, SQL or secret in it) and returns it for the connection, which tells the client only a
/// fixed text.
pub(crate) fn logged(what: &str, error: &OfficeError) -> String {
    eprintln!("agentic-org-office: {what} failed: {error}");
    log_causes(error);
    error.to_string()
}

/// The causes behind a storage failure (a path, the OS error, SQLite's text) belong in the log
/// and not on the pipe or the socket; they never hold the key or the token.
pub(crate) fn log_causes(error: &dyn std::error::Error) {
    let mut cause = std::error::Error::source(error);
    while let Some(inner) = cause {
        eprintln!("agentic-org-office:   caused by: {inner}");
        cause = inner.source();
    }
}

pub(crate) fn emit(control: &mut Control, event: &ServerEvent) {
    // The host may already be gone; the server notices at EOF.
    let _ = control.emit(event);
}

pub(crate) fn fail(control: &mut Control, code: FailCode, message: &str) -> i32 {
    // The host's log is this process's stderr: say what failed (a fixed text, never a secret).
    eprintln!("agentic-org-office: {message}");
    emit(
        control,
        &ServerEvent::Failed {
            code,
            message: message.to_owned(),
        },
    );
    1
}

pub(crate) fn fail_with(control: &mut Control, error: &OfficeError) -> i32 {
    // The causes (a path, the OS error) go to stderr, the host's log, with the home folder shown
    // as `~` (TASK-333.79). The failed event can reach a client, so it keeps `Display`, which
    // never carries a path, SQL or a key.
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    eprintln!(
        "agentic-org-office: {}",
        with_causes(error, home.as_deref().and_then(|h| h.to_str()))
    );
    fail(control, fail_code(error), &error.to_string())
}

/// `error` and each cause behind it, `: `-joined, with every path that starts at `home` shown
/// from `~`.
fn with_causes(error: &dyn std::error::Error, home: Option<&str>) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(inner) = cause {
        text = format!("{text}: {inner}");
        cause = inner.source();
    }
    match home.map(|h| h.trim_end_matches('/')) {
        Some(home) if !home.is_empty() => redact_home(&text, home),
        _ => text,
    }
}

/// Replaces `home` with `~` where it is a whole path prefix: not inside a longer name
/// (`/home/a` in `/home/ab` or `/x/home/a`), and followed by `/` or the path's end.
fn redact_home(text: &str, home: &str) -> String {
    let path_char = |c: char| c.is_alphanumeric() || "/._-~".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(home) {
        let after = &rest[at + home.len()..];
        let starts = !rest[..at].chars().next_back().is_some_and(path_char);
        let ends = after
            .chars()
            .next()
            .is_none_or(|c| c == '/' || !path_char(c));
        out.push_str(&rest[..at]);
        out.push_str(if starts && ends { "~" } else { home });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The code the host is told for an office error.
pub(crate) fn fail_code(error: &OfficeError) -> FailCode {
    match error {
        OfficeError::InvalidName(_) => FailCode::InvalidName,
        OfficeError::OfficeExists | OfficeError::AlreadyExists => FailCode::AlreadyExists,
        OfficeError::InUse => FailCode::InUse,
        // `NotFound` on `--office`: serving an office that does not exist is a bad argument.
        OfficeError::NotFound => FailCode::InvalidRequest,
        // Everything else `Invalid` that the office still reports describes the disk (databases
        // of another office, a folder that is not plain, a stray file): the server has already
        // checked the arguments and the first line. `invalid_request` is fatal for the host until
        // a new binary; a repaired folder must be restartable.
        OfficeError::Invalid(_) => FailCode::StorageError,
        _ => FailCode::StorageError,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TASK-333.79: the host's log names the failing path and cause, home shown as `~`.
    #[test]
    fn a_storage_failure_names_its_causes_with_home_redacted_by_prefix() {
        let cause = std::io::Error::other(
            "projection of /home/a/x/.mcp.json: no family owns this path (/home/ab, /y/home/a)",
        );
        assert_eq!(
            with_causes(&OfficeError::storage(cause), Some("/home/a/")),
            "the office could not read or write its storage: projection of ~/x/.mcp.json: \
             no family owns this path (/home/ab, /y/home/a)"
        );
    }
}
