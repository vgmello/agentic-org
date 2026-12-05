//! Shared catalog and DTOs for supported local CLI agent runtimes (`TASK-271`).
//!
//! Pure data definitions with zero I/O so host setup, onboarding, CLI diagnostics, and session
//! orchestration share one canonical Top-6 runtime inventory (`claude`, `codex`, `agy`, `gemini`,
//! `kimi`, `pi`).

use serde::{Deserialize, Serialize};

use crate::call::Call;

/// Static metadata for one supported local agent CLI runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownCliRuntime {
    /// Canonical runtime driver identifier (e.g. `"claude"`, `"agy"`, `"gemini"`).
    pub id: &'static str,
    /// Human-readable display name.
    pub display_name: &'static str,
    /// Executable binary name probed on `PATH` and standard user-local bin folders.
    pub binary_name: &'static str,
    /// Wire protocol family spoken by the runtime (`"stream_json"`, `"app_server"`, `"acp"`).
    pub protocol: &'static str,
    /// Default provider type used when registering a connection for this runtime.
    pub provider_type: &'static str,
    /// Alternate aliases matched ASCII case-insensitively.
    pub aliases: &'static [&'static str],
}

/// Canonical Top-6 CLI runtimes supported by Agentic Org onboarding and auto-detection.
pub const KNOWN_CLI_RUNTIMES: &[KnownCliRuntime] = &[
    KnownCliRuntime {
        id: "claude",
        display_name: "Claude Code",
        binary_name: "claude",
        protocol: "stream_json",
        provider_type: "anthropic",
        aliases: &["anthropic", "claude-code"],
    },
    KnownCliRuntime {
        id: "codex",
        display_name: "Codex CLI",
        binary_name: "codex",
        protocol: "app_server",
        provider_type: "openai",
        aliases: &["openai", "gpt"],
    },
    KnownCliRuntime {
        id: "agy",
        display_name: "Antigravity CLI",
        binary_name: "agy",
        protocol: "acp",
        provider_type: "google",
        aliases: &["google", "antigravity", "antigravity-cli"],
    },
    KnownCliRuntime {
        id: "gemini",
        display_name: "Gemini CLI",
        binary_name: "gemini",
        protocol: "acp",
        provider_type: "google",
        aliases: &["gemini-cli"],
    },
    KnownCliRuntime {
        id: "kimi",
        display_name: "Kimi Code CLI",
        binary_name: "kimi",
        protocol: "acp",
        provider_type: "moonshot",
        aliases: &["kimi-cli", "kimi-code", "moonshot"],
    },
    KnownCliRuntime {
        id: "pi",
        display_name: "Pi ACP",
        binary_name: "pi-acp",
        protocol: "acp",
        provider_type: "pi",
        aliases: &["pi-acp", "pi-coding-agent"],
    },
];

/// Resolves a runtime identifier or alias against [`KNOWN_CLI_RUNTIMES`] (ASCII case-insensitive).
///
/// Canonical IDs always win over aliases; unknown names return `None`.
pub fn known_cli_runtime(name: &str) -> Option<&'static KnownCliRuntime> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    KNOWN_CLI_RUNTIMES
        .iter()
        .find(|rt| rt.id.eq_ignore_ascii_case(trimmed))
        .or_else(|| {
            KNOWN_CLI_RUNTIMES.iter().find(|rt| {
                rt.aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(trimmed))
            })
        })
}

/// Serializable host auto-detection record for one CLI runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedCliRuntime {
    pub runtime_id: String,
    pub display_name: String,
    pub binary_name: String,
    pub protocol: String,
    pub provider_type: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
}

/// Office RPC listing detected local CLI runtimes on the target office host (`TASK-418`).
pub struct ProviderCliRuntimesList;

/// Request parameters for `provider.cli_runtimes.list`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderCliRuntimesListParams {
    /// When `true`, return only runtimes whose executable is currently installed on this office.
    #[serde(default)]
    pub installed_only: bool,
}

/// Response payload for `provider.cli_runtimes.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCliRuntimesListResult {
    /// Office whose host environment was probed.
    pub office_id: String,
    /// Detected CLI runtime records in canonical [`KNOWN_CLI_RUNTIMES`] order.
    pub runtimes: Vec<DetectedCliRuntime>,
}

impl Call for ProviderCliRuntimesList {
    const METHOD: &'static str = "provider.cli_runtimes.list";
    type Params = ProviderCliRuntimesListParams;
    type Result = ProviderCliRuntimesListResult;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_cli_runtimes_list_contract_roundtrips_and_rejects_unknown_fields() {
        assert_eq!(
            ProviderCliRuntimesList::METHOD,
            "provider.cli_runtimes.list"
        );
        let empty: ProviderCliRuntimesListParams = serde_json::from_str("{}").unwrap();
        assert!(!empty.installed_only);
        let filtered: ProviderCliRuntimesListParams =
            serde_json::from_str(r#"{"installed_only":true}"#).unwrap();
        assert!(filtered.installed_only);
        assert!(serde_json::from_str::<ProviderCliRuntimesListParams>(r#"{"unknown":1}"#).is_err());

        let result = ProviderCliRuntimesListResult {
            office_id: "0193a5c0-0000-7000-8000-000000000002".into(),
            runtimes: vec![DetectedCliRuntime {
                runtime_id: "claude".into(),
                display_name: "Claude Code".into(),
                binary_name: "claude".into(),
                protocol: "stream_json".into(),
                provider_type: "anthropic".into(),
                installed: true,
                binary_path: Some("/usr/local/bin/claude".into()),
            }],
        };
        let encoded = serde_json::to_string(&result).unwrap();
        let decoded: ProviderCliRuntimesListResult = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, result);
    }

    #[test]
    fn known_cli_runtimes_cover_top_six_with_unique_ids_and_binaries() {
        assert_eq!(KNOWN_CLI_RUNTIMES.len(), 6);
        let ids: Vec<&str> = KNOWN_CLI_RUNTIMES.iter().map(|r| r.id).collect();
        assert_eq!(ids, ["claude", "codex", "agy", "gemini", "kimi", "pi"]);

        for (query, expected) in [
            ("claude", "claude"),
            ("ANTHROPIC", "claude"),
            ("codex", "codex"),
            ("gpt", "codex"),
            ("agy", "agy"),
            ("antigravity", "agy"),
            ("gemini", "gemini"),
            ("gemini-cli", "gemini"),
            ("kimi", "kimi"),
            ("moonshot", "kimi"),
            ("pi", "pi"),
            ("pi-acp", "pi"),
        ] {
            assert_eq!(
                known_cli_runtime(query).map(|r| r.id),
                Some(expected),
                "query={query}"
            );
        }
        assert!(known_cli_runtime("").is_none());
        assert!(known_cli_runtime("unknown-cli").is_none());
    }
}
