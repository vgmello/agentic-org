//! Refusing browser-opener adapter compiled on every target.

#[cfg_attr(
    all(not(test), any(target_os = "macos", target_os = "linux")),
    expect(
        dead_code,
        reason = "refusing adapter is compiled and tested on every target"
    )
)]
pub(super) fn can_open_browser() -> bool {
    false
}

#[cfg_attr(
    all(not(test), any(target_os = "macos", target_os = "linux")),
    expect(
        dead_code,
        reason = "refusing adapter is compiled and tested on every target"
    )
)]
pub(super) fn open_url(_url: &str) -> Result<(), String> {
    Err("default browser launching is not supported on this platform".to_owned())
}
