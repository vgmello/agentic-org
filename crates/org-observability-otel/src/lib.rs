//! The OpenTelemetry SDK behind the observability facade: batch processors for logs and spans,
//! and the tracing bridge that turns `org.*` tracing events into log records. Exporters are
//! the caller's (the host's OTLP ones, or a test's in-memory ones): this crate has no network.

#![forbid(unsafe_code)]

use std::time::Duration;

use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_sdk::logs::{LogExporter, SdkLoggerProvider};
use opentelemetry_sdk::trace::{SdkTracerProvider, SpanExporter};
use opentelemetry_sdk::Resource;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::Layer;

/// The installed SDK. Dropping it without [`OtelGuard::shutdown`] loses what is still batched.
#[derive(Debug)]
pub struct OtelGuard {
    logs: SdkLoggerProvider,
    traces: SdkTracerProvider,
}

impl OtelGuard {
    /// Exports what is batched, now.
    pub fn flush(&self) {
        let _ = self.logs.force_flush();
        let _ = self.traces.force_flush();
    }

    /// Flushes and stops both processors, each within `timeout`.
    pub fn shutdown(self, timeout: Duration) {
        let _ = self.logs.shutdown_with_timeout(timeout);
        let _ = self.traces.shutdown_with_timeout(timeout);
    }
}

/// Installs the SDK as the process's tracing subscriber and global tracer provider, for
/// `service`. Only `org.*` targets are exported, so an exporter's own dependencies (HTTP
/// client and so on) never log into it. Fails if a tracing subscriber is already set.
pub fn install(
    service: &'static str,
    logs: impl LogExporter + 'static,
    spans: impl SpanExporter + 'static,
) -> Result<OtelGuard, String> {
    let resource = Resource::builder().with_service_name(service).build();
    let logs = SdkLoggerProvider::builder()
        .with_resource(resource.clone())
        .with_batch_exporter(logs)
        .build();
    let traces = SdkTracerProvider::builder()
        .with_resource(resource)
        .with_batch_exporter(spans)
        .build();
    let bridge = OpenTelemetryTracingBridge::new(&logs)
        .with_filter(filter_fn(|meta| meta.target().starts_with("org.")));
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(bridge))
        .map_err(|e| e.to_string())?;
    opentelemetry::global::set_tracer_provider(traces.clone());
    Ok(OtelGuard { logs, traces })
}
