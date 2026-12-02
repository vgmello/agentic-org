//! A valid office line reaches the log exporter with its IDs; a forged one doesn't.

use opentelemetry::logs::AnyValue;
use opentelemetry_sdk::logs::InMemoryLogExporter;
use opentelemetry_sdk::trace::InMemorySpanExporter;

#[test]
fn only_valid_diag_lines_are_exported() {
    let logs = InMemoryLogExporter::default();
    let otel =
        org_observability_otel::install("test", logs.clone(), InMemorySpanExporter::default())
            .unwrap();
    let valid = br#"{"diag":"v1","event":"session.start","member.id":"emp_1","session.id":"run-2","reason":"started"}"#;
    org_observability::relay_line("office_9", valid);
    for forged in [
        &br#"{"diag":"v1","event":"session.pwned","member.id":"emp_1","reason":"x"}"#[..],
        br#"{"diag":"v1","event":"session.start","member.id":"emp 1","reason":"x"}"#,
        br#"{"diag":"v1","event":"session.start","member.id":"e","reason":"x","extra":"y"}"#,
        br#"{"diag":"v2","event":"session.start","member.id":"e","reason":"x"}"#,
    ] {
        org_observability::relay_line("office_9", forged);
    }
    otel.flush();

    let records = logs.get_emitted_logs().unwrap();
    assert_eq!(records.len(), 1);
    let attr = |key: &str| {
        records[0]
            .record
            .attributes_iter()
            .find(|(k, _)| k.as_str() == key)
            .map(|(_, v)| v.clone())
    };
    let text = |s: &str| Some(AnyValue::String(s.to_owned().into()));
    assert_eq!(attr("office.id"), text("office_9"));
    assert_eq!(attr("member.id"), text("emp_1"));
    assert_eq!(attr("session.id"), text("run-2"));
}
