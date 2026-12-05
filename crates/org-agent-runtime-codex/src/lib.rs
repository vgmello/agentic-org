//! # org-agent-runtime-codex: sans-I/O OpenAI Codex (GPT) adapter
//!
//! Implements the [`org_agent_runtime::AgentRuntime`] and [`org_agent_runtime::Session`]
//! contracts for Codex CLI (`codex app-server --stdio`).
//!
//! This crate performs **no I/O and spawns no processes**: `org-supervise` executes every
//! [`org_agent_runtime::LaunchPlan`] and [`org_agent_runtime::ProbePlan`].

#![forbid(unsafe_code)]

mod plan;
mod probe;
mod protocol;
mod session;
mod transcript;

use org_agent_runtime::transcript::TranscriptParser;
use org_agent_runtime::{
    AgentRuntime, Capabilities, CostBasis, ImageInputMode, LaunchContext, LaunchPlan,
    MidTurnDelivery, NativeResumeScope, OperatorRulesLayout, PlanError, Probe, ProbeContext,
    ProbeOutput, ProbeResult, ProbeRun, RuntimeHostProfile, RuntimeId, Session, SessionSpec,
    UsageScope, VersionRange,
};

pub use crate::plan::{OPERATOR_RULES_DIR, OPERATOR_RULES_FILE_NAME};

use crate::plan::{build_headless_plan, build_take_over_plan};
use crate::probe::{TESTED_VERSION_MAX, TESTED_VERSION_MIN};
use crate::session::CodexSession;

/// Stateless factory for Codex (`codex app-server --stdio`) headless and take-over sessions.
#[derive(Debug, Default, Clone, Copy)]
pub struct CodexRuntime;

impl CodexRuntime {
    /// Creates a new stateless Codex CLI runtime adapter.
    pub const fn new() -> Self {
        Self
    }
}

impl AgentRuntime for CodexRuntime {
    fn id(&self) -> RuntimeId {
        RuntimeId::try_from("codex").expect("static runtime id `codex` is valid")
    }

    fn binary_name(&self) -> &'static str {
        "codex"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            mid_turn_delivery: MidTurnDelivery::NativeSteer,
            image_input: ImageInputMode::LocalPath,
            interrupt_in_band: true,
            idle_interrupt_ends_turn: false,
            approval_bridge: true,
            deny_message_reaches_model: true,
            runtime_cancels_approvals: true,
            unsolicited_turns: false,
            session_id_known_up_front: false,
            resume_ignores_cwd: false,
            native_resume_scope: NativeResumeScope::SameHarnessApiKey,
            resume_applies_instructions: true,
            reads_workspace_instruction_files: false,
            tools_detach_from_group: true,
            take_over: true,
            // Enforcement flags stay false until live-binary tests verify each guarantee,
            // keeping the office approval-bridge fallback active (B2).
            enforces_writable_roots: false,
            enforces_deny_write: false,
            enforces_deny_read: false,
            enforces_unix_socket_allowlist: false,
            enforces_tool_allowlist: false,
            enforces_deny_rules: false,
            usage_scope: UsageScope::TurnDelta,
            cost: CostBasis::None,
            enforces_tested_versions: false,
            tested_versions: VersionRange {
                min: TESTED_VERSION_MIN.to_owned(),
                max: TESTED_VERSION_MAX.to_owned(),
            },
        }
    }

    fn plan_session(
        &self,
        spec: &SessionSpec,
        ctx: &LaunchContext,
    ) -> Result<(LaunchPlan, Box<dyn Session>), PlanError> {
        let caps = self.capabilities();
        let (plan, thread_cfg) = build_headless_plan(spec, ctx, &caps)?;
        let session = CodexSession::new(thread_cfg);
        Ok((plan, Box::new(session)))
    }

    fn plan_take_over(
        &self,
        spec: &SessionSpec,
        ctx: &LaunchContext,
        cols: u16,
        rows: u16,
    ) -> Result<LaunchPlan, PlanError> {
        let caps = self.capabilities();
        build_take_over_plan(spec, ctx, &caps, cols, rows)
    }

    fn plan_probe(&self, probe: Probe, ctx: &ProbeContext) -> Option<ProbeRun> {
        probe::plan_probe(probe, ctx)
    }

    fn parse_probe(&self, probe: Probe, out: &ProbeOutput) -> ProbeResult {
        probe::parse_probe(probe, out)
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["openai", "codex-cli", "gpt"]
    }

    fn host_profile(&self) -> RuntimeHostProfile {
        RuntimeHostProfile {
            host_config_subdir: Some(".codex"),
            config_credential_files: &["auth.json"],
            host_credential_files: &[],
            uses_host_oauth_token_injection: false,
            isolates_host_config_in_private_home: true,
            uses_mount_mask_sandbox: true,
            keeps_allow_on_mount_mask_prune: true,
            needs_explicit_sandbox_ro_dirs: false,
            sandbox_settings_file: None,
            uses_outer_os_sandbox: false,
            outer_sandbox_superseded_flag: None,
            outer_sandbox_required_config_files: &[],
            outer_sandbox_isolated_state_rel: None,
            outer_sandbox_persist_subdirs: &[],
        }
    }

    fn operator_rules_layout(&self) -> Option<OperatorRulesLayout> {
        Some(OperatorRulesLayout {
            ancestor_dirs: &[".codex"],
            rules_dir: OPERATOR_RULES_DIR,
            office_rules_file: OPERATOR_RULES_FILE_NAME,
        })
    }

    fn endpoint_env_var(&self) -> Option<&'static str> {
        Some("OPENAI_BASE_URL")
    }

    fn auth_env_var(&self, subscription_cli: bool, _secret: &str) -> Option<&'static str> {
        Some(if subscription_cli {
            "CODEX_ACCESS_TOKEN"
        } else {
            "OPENAI_API_KEY"
        })
    }

    fn transcript_parser(&self) -> Option<&dyn TranscriptParser> {
        Some(&transcript::CODEX_TRANSCRIPT_PARSER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_auth_error_replies_are_ordinary_replies_for_codex() {
        // Codex has no in-band expired-credentials reply, so the default applies and
        // Claude's 401 forms are ordinary reply text.
        let runtime = CodexRuntime::new();
        for reply in [
            r#"Failed to authenticate. API Error: 401 {"type":"error","error":{"type":"authentication_error","message":"OAuth token has expired."}}"#,
            "401 OAuth access token has expired",
            "OAuth access token has expired",
            "API Error: 401 OAuth token has expired",
        ] {
            assert!(!runtime.reply_signals_auth_expired(reply), "{reply:?}");
        }
    }

    #[test]
    fn host_profile_declares_codex_auth_json_credential_file() {
        let profile = CodexRuntime::new().host_profile();
        assert_eq!(profile.host_config_subdir, Some(".codex"));
        assert_eq!(profile.config_credential_files, &["auth.json"]);
        assert!(profile.host_credential_files.is_empty());
        assert!(profile.isolates_host_config_in_private_home);
        assert!(profile.uses_mount_mask_sandbox);
        assert!(profile.keeps_allow_on_mount_mask_prune);
    }
}
