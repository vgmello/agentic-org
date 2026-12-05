//! HTTP response compression negotiation (`Accept-Encoding`) and bounded gzip encoding.
//!
//! Pure-Rust (`flate2` `rust_backend`) so the sandboxed web process requires no native
//! shared libraries, FFI, or filesystem access. Streaming responses (`text/event-stream`,
//! attachment downloads) and responses carrying `Set-Cookie` are never compressed.

use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;
use hyper::body::Bytes;
use hyper::header::{HeaderMap, HeaderValue, ACCEPT_ENCODING, VARY};

/// Responses smaller than this threshold are sent uncompressed to avoid framing overhead.
pub(crate) const MIN_COMPRESS_BYTES: usize = 1024;

/// Returns `true` when the request's `Accept-Encoding` header permits `gzip` (`q > 0`).
pub(crate) fn accepts_gzip(headers: &HeaderMap) -> bool {
    let mut gzip_allowed = false;
    let mut gzip_forbidden = false;
    let mut wildcard_allowed = false;

    for raw in headers.get_all(ACCEPT_ENCODING) {
        let Ok(value) = raw.to_str() else {
            continue;
        };
        for entry in value.split(',') {
            let mut parts = entry.split(';');
            let Some(coding) = parts.next().map(str::trim) else {
                continue;
            };
            if coding.is_empty() {
                continue;
            }
            let Some(quality) = parse_quality(parts) else {
                continue;
            };
            if coding.eq_ignore_ascii_case("gzip") || coding.eq_ignore_ascii_case("x-gzip") {
                if quality == 0 {
                    gzip_forbidden = true;
                } else {
                    gzip_allowed = true;
                }
            } else if coding == "*" && quality > 0 {
                wildcard_allowed = true;
            }
        }
    }

    !gzip_forbidden && (gzip_allowed || wildcard_allowed)
}

/// Parses optional RFC 9110 `q` parameter as thousandths (`0..=1000`), returning `None` if malformed.
fn parse_quality<'a>(params: impl Iterator<Item = &'a str>) -> Option<u16> {
    let mut quality: Option<u16> = None;
    for param in params {
        let param = param.trim();
        if param.is_empty() {
            continue;
        }
        let (name, value) = param.split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("q") {
            continue;
        }
        if quality.is_some() {
            return None;
        }
        quality = Some(parse_qvalue_millis(value.trim())?);
    }
    Some(quality.unwrap_or(1000))
}

/// Strict RFC 9110 §12.4.2 qvalue parser (`0`..`1` with up to 3 decimal places) -> `0..=1000`.
fn parse_qvalue_millis(raw: &str) -> Option<u16> {
    match raw.split_once('.') {
        None => match raw {
            "0" => Some(0),
            "1" => Some(1000),
            _ => None,
        },
        Some(("1", frac)) => {
            if frac.len() <= 3 && frac.bytes().all(|b| b == b'0') {
                Some(1000)
            } else {
                None
            }
        }
        Some(("0", frac)) => {
            if frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut millis = 0u16;
            let mut scale = 100u16;
            for b in frac.bytes() {
                millis += u16::from(b - b'0') * scale;
                scale /= 10;
            }
            Some(millis)
        }
        Some(_) => None,
    }
}

/// Whitelist of text/structured MIME types eligible for gzip compression.
/// Explicitly excludes `text/event-stream` and already-compressed binary formats.
pub(crate) fn is_compressible_mime(mime: &str) -> bool {
    let media = mime.split(';').next().unwrap_or_default().trim();
    matches!(
        media.to_ascii_lowercase().as_str(),
        "application/json"
            | "text/html"
            | "text/javascript"
            | "application/javascript"
            | "text/css"
            | "image/svg+xml"
            | "text/plain"
            | "application/manifest+json"
    )
}

/// Compresses `input` with fast gzip when `input.len() >= MIN_COMPRESS_BYTES` and the
/// compressed payload is strictly smaller than `input`.
pub(crate) fn compress_gzip(input: &[u8]) -> Option<Bytes> {
    if input.len() < MIN_COMPRESS_BYTES {
        return None;
    }
    let mut encoder = GzEncoder::new(Vec::with_capacity(input.len() / 2), Compression::fast());
    encoder.write_all(input).ok()?;
    let compressed = encoder.finish().ok()?;
    (compressed.len() < input.len()).then(|| Bytes::from(compressed))
}

/// Ensures `Accept-Encoding` is listed in `Vary` without clobbering existing tokens or `*`.
pub(crate) fn append_vary_accept_encoding(headers: &mut HeaderMap) {
    let already_covered = headers
        .get_all(VARY)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|token| {
            let token = token.trim();
            token == "*" || token.eq_ignore_ascii_case("accept-encoding")
        });
    if !already_covered {
        headers.append(VARY, HeaderValue::from_static("Accept-Encoding"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::io::Read;

    fn headers_with(values: &[&str]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for value in values {
            map.append(ACCEPT_ENCODING, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn accepts_gzip_respects_rfc9110_qvalues_and_wildcards() {
        assert!(!accepts_gzip(&HeaderMap::new()));
        assert!(!accepts_gzip(&headers_with(&["identity"])));
        assert!(!accepts_gzip(&headers_with(&["br, deflate"])));
        assert!(accepts_gzip(&headers_with(&["gzip"])));
        assert!(accepts_gzip(&headers_with(&["br, GZIP, deflate"])));
        assert!(accepts_gzip(&headers_with(&["x-gzip;q=0.5"])));
        assert!(accepts_gzip(&headers_with(&["*"])));
        assert!(accepts_gzip(&headers_with(&["*;q=0.1"])));
        assert!(!accepts_gzip(&headers_with(&["*;q=0"])));
        assert!(!accepts_gzip(&headers_with(&["gzip;q=0"])));
        assert!(!accepts_gzip(&headers_with(&["gzip;q=0.000, *"])));
        assert!(!accepts_gzip(&headers_with(&["gzip;q=1.5"])));
        assert!(!accepts_gzip(&headers_with(&["gzip;q=-0.5"])));
        assert!(!accepts_gzip(&headers_with(&["gzip;q=abc"])));
        assert!(accepts_gzip(&headers_with(&["br", "gzip"])));
        assert!(!accepts_gzip(&headers_with(&["gzip", "gzip;q=0"])));
    }

    #[test]
    fn compressible_mime_whitelist_excludes_sse_and_binaries() {
        for ok in [
            "application/json",
            "application/json; charset=utf-8",
            "text/html; charset=utf-8",
            "text/javascript; charset=utf-8",
            "application/javascript",
            "text/css; charset=utf-8",
            "image/svg+xml",
            "text/plain; charset=utf-8",
            "application/manifest+json; charset=utf-8",
        ] {
            assert!(is_compressible_mime(ok), "{ok} should be compressible");
        }
        for skip in [
            "text/event-stream",
            "text/event-stream; charset=utf-8",
            "image/png",
            "image/jpeg",
            "image/webp",
            "image/x-icon",
            "font/woff2",
            "application/pdf",
            "application/zip",
            "application/octet-stream",
        ] {
            assert!(!is_compressible_mime(skip), "{skip} must not be compressed");
        }
    }

    #[test]
    fn compress_gzip_enforces_threshold_and_roundtrips() {
        let small = vec![b'a'; MIN_COMPRESS_BYTES - 1];
        assert!(compress_gzip(&small).is_none());

        let large = b"{\"items\":[{\"id\":1,\"title\":\"hello world\"}]}".repeat(64);
        assert!(large.len() >= MIN_COMPRESS_BYTES);
        let compressed = compress_gzip(&large).expect("compressible JSON compresses");
        assert!(compressed.len() < large.len());

        let mut decoder = GzDecoder::new(compressed.as_ref());
        let mut roundtrip = Vec::new();
        decoder.read_to_end(&mut roundtrip).unwrap();
        assert_eq!(roundtrip, large);
    }

    #[test]
    fn append_vary_avoids_duplicates_and_preserves_existing_values() {
        let mut map = HeaderMap::new();
        append_vary_accept_encoding(&mut map);
        append_vary_accept_encoding(&mut map);
        assert_eq!(map.get_all(VARY).iter().count(), 1);
        assert_eq!(map[VARY], "Accept-Encoding");

        let mut with_origin = HeaderMap::new();
        with_origin.insert(VARY, HeaderValue::from_static("Origin"));
        append_vary_accept_encoding(&mut with_origin);
        assert_eq!(with_origin.get_all(VARY).iter().count(), 2);

        let mut with_star = HeaderMap::new();
        with_star.insert(VARY, HeaderValue::from_static("*"));
        append_vary_accept_encoding(&mut with_star);
        assert_eq!(with_star.get_all(VARY).iter().count(), 1);
    }
}
