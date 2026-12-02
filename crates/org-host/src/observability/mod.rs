//! Host-only OTLP export (doc-115): the host's spawn spans and the office events it relays go
//! to an OTLP/HTTP collector, configured by the standard `OTEL_*` variables. Unset, nothing is
//! installed and the facade stays a no-op.
//!
//! shortcut: token in OTEL_EXPORTER_OTLP_HEADERS via a 0600 systemd drop-in; loopback http
//! only; upgrade to HostSecrets + TLS.

use std::env;
use std::time::Duration;

use opentelemetry_otlp::{LogExporter, SpanExporter, WithExportConfig};
pub use org_observability_otel::OtelGuard;

use crate::host_log;

const ENDPOINT: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
const EXPORT_TIMEOUT: Duration = Duration::from_secs(2);

/// Installs export when `OTEL_EXPORTER_OTLP_ENDPOINT` names a loopback `http://` collector,
/// unless `OTEL_SDK_DISABLED=true` or `ORG_TELEMETRY_MODE=off`. Any failure is logged once
/// and leaves export off: telemetry never stops the host.
pub fn start_from_env() -> Option<OtelGuard> {
    let endpoint = env::var(ENDPOINT).ok()?;
    if env::var("OTEL_SDK_DISABLED").is_ok_and(|v| v.eq_ignore_ascii_case("true"))
        || env::var("ORG_TELEMETRY_MODE").is_ok_and(|v| v == "off")
    {
        return None;
    }
    if !is_loopback_http(&endpoint) {
        host_log::log(&format!(
            "telemetry off: {ENDPOINT} must be a loopback http:// URL"
        ));
        return None;
    }
    // No `with_endpoint`: the exporters read the variable and append `/v1/logs`, `/v1/traces`.
    let started = LogExporter::builder()
        .with_http()
        .with_timeout(EXPORT_TIMEOUT)
        .build()
        .and_then(|logs| {
            let spans = SpanExporter::builder()
                .with_http()
                .with_timeout(EXPORT_TIMEOUT)
                .build()?;
            Ok((logs, spans))
        })
        .map_err(|e| e.to_string())
        .and_then(|(logs, spans)| org_observability_otel::install("agentic-org-host", logs, spans));
    started
        .inspect_err(|e| host_log::log(&format!("telemetry off: {e}")))
        .ok()
}

fn is_loopback_http(endpoint: &str) -> bool {
    let Some(rest) = endpoint.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}
