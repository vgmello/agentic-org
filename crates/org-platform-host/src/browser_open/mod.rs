//! Best-effort OS default-browser launcher for interactive `agentic-org setup` (`TASK-383`).
//!
//! Validates strictly that the target is an `http://` or `https://` URL without control
//! characters or whitespace before delegating to the OS adapter. Zero shell interpolation.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod refused;

#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use refused as imp;

const MAX_URL_BYTES: usize = 2048;

/// Returns `true` when this process is attached to an interactive local desktop session where
/// launching a default browser makes sense (never over SSH or headless Linux).
pub fn can_open_browser() -> bool {
    imp::can_open_browser()
}

/// Opens a validated `http://` or `https://` URL in the OS default browser without blocking.
pub fn open_url(url: &str) -> Result<(), String> {
    validate_browser_url(url)?;
    imp::open_url(url)
}

/// Validates that `url` is a plain ASCII `http://` or `https://` URL with a non-empty authority,
/// no control characters or whitespace, and bounded length.
pub fn validate_browser_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.len() > MAX_URL_BYTES {
        return Err("browser URL is empty or exceeds 2048 bytes".to_owned());
    }
    if !url.is_ascii() {
        return Err("browser URL must contain ASCII characters only".to_owned());
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("browser URL must start with http:// or https://".to_owned());
    }
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    if after_scheme.is_empty() || after_scheme.starts_with(['/', '?', '#', '@', ':']) {
        return Err("browser URL must include a host".to_owned());
    }
    if url
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err("browser URL must not contain whitespace or control characters".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{refused, validate_browser_url};

    #[test]
    fn browser_url_validation_accepts_http_https_and_rejects_hostile_schemes() {
        assert!(validate_browser_url("https://agentic-org.internal").is_ok());
        assert!(validate_browser_url("http://127.0.0.1:7420/register?token=abc").is_ok());
        assert!(validate_browser_url("file:///etc/passwd").is_err());
        assert!(validate_browser_url("javascript:alert(1)").is_err());
        assert!(validate_browser_url("https://").is_err());
        assert!(validate_browser_url("https://?a").is_err());
        assert!(validate_browser_url("https://#a").is_err());
        assert!(validate_browser_url("https://@a").is_err());
        assert!(validate_browser_url("https://:80").is_err());
        assert!(validate_browser_url("https://agentic-org.internal/\u{202e}x").is_err());
        assert!(validate_browser_url("https://agentic-org.internal/\nopen").is_err());
        assert!(validate_browser_url("https://agentic-org.internal/ bad").is_err());
        let too_long = format!("https://agentic-org.internal/{}", "a".repeat(2048));
        assert!(validate_browser_url(&too_long).is_err());
    }

    #[test]
    fn refusing_browser_opener_always_fails_closed() {
        assert!(!refused::can_open_browser());
        assert!(refused::open_url("https://agentic-org.internal").is_err());
    }
}
