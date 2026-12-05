//! Untrusted GitHub text sanitization and secret redaction.
//!
//! Every GitHub-originated title, author login, branch name, comment, and CI output
//! passes through `org_redact::redact_text` and `org_redact::sanitize` BEFORE being
//! persisted or returned to humans/agents.

use org_redact::redact_text;
use org_redact::sanitize::{sanitize_single_line_display, sanitize_untrusted_body};

/// Maximum UTF-8 bytes for fenced untrusted GitHub context.
pub const MAX_FENCED_CONTEXT_BYTES: usize = 16 * 1024;

/// Opening fence prefix for untrusted GitHub content.
pub const UNTRUSTED_GITHUB_OPEN: &str = "<<<UNTRUSTED_GITHUB_CONTEXT";
/// Closing fence delimiter for untrusted GitHub content.
pub const UNTRUSTED_GITHUB_CLOSE: &str = "<<<END_UNTRUSTED_GITHUB_CONTEXT>>>";

/// Redacts secrets, strips ANSI/control/BiDi characters, neutralizes fence delimiters, collapses
/// whitespace onto one line, and truncates safely on a UTF-8 char boundary.
pub fn sanitize_github_meta(raw: &str, max_bytes: usize) -> String {
    let redacted = redact_text(raw, &[]);
    let single_line = sanitize_single_line_display(&redacted);
    sanitize_untrusted_body(&single_line, max_bytes)
}

/// Redacts secrets, strips control/invisible characters (preserving newlines and tabs),
/// neutralizes fence breakout delimiters (`<<<`, `>>>`, `===`), and truncates safely on a UTF-8
/// char boundary.
pub fn sanitize_github_body(raw: &str, max_bytes: usize) -> String {
    let redacted = redact_text(raw, &[]);
    sanitize_untrusted_body(&redacted, max_bytes)
}
