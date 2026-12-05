//! The [`AgentRuntime`] factory trait and [`PlanError`].

use std::fmt;

use crate::toolless::ToollessPromptAdapter;
use crate::transcript::TranscriptParser;
use crate::{
    Capabilities, LaunchContext, LaunchPlan, Probe, ProbeContext, ProbeOutput, ProbeResult,
    ProbeRun, RuntimeId, Session, SessionSpec,
};

/// Host-home configuration, credential denial, and sandbox profile declared by a runtime adapter.
///
/// Allows host-side orchestration (`org-office-sessions`) to adapt credential denies, host config
/// mounts, OAuth refresh eligibility, and sandbox staging without branching on vendor runtime IDs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuntimeHostProfile {
    /// Subdirectory under the host user's `$HOME` holding this runtime's CLI subscription config
    /// (e.g. `Some(".codex")`, `Some(".gemini")`), or `None` when the host config directory must
    /// never be mounted into isolated sessions (e.g. Claude, so host plugins never load).
    pub host_config_subdir: Option<&'static str>,
    /// Credential file paths relative to `host_config_subdir` under `$HOME` that must always be
    /// read-denied to sandboxed agents (`S2`).
    pub config_credential_files: &'static [&'static str],
    /// Credential file paths relative to the host user's `$HOME` (e.g.
    /// `".claude/.credentials.json"`) that must always be read-denied to sandboxed agents (`S2`)
    /// even when `host_config_subdir` is `None`.
    pub host_credential_files: &'static [&'static str],
    /// Whether this runtime requires host-local OAuth token injection and reactive refresh for
    /// `subscription_cli` routes (e.g. Claude Code `CLAUDE_CODE_OAUTH_TOKEN`).
    pub uses_host_oauth_token_injection: bool,
    /// Whether host-subscription auth isolates this runtime's config directory inside the
    /// agent's private home (`<agent_home>/<host_config_subdir>/`) by staging private copies of
    /// `config_credential_files` from host `$HOME/<host_config_subdir>/` instead of pointing
    /// `LaunchContext::config_dir` at the shared host config directory (`TASK-456`).
    ///
    /// When `true`, host `$HOME/<host_config_subdir>/**` remains fully denied in the session
    /// sandbox and policy, transcripts and mutable runtime state stay strictly under the agent's
    /// private home, and staged private credential files remain read-denied to agent tools.
    pub isolates_host_config_in_private_home: bool,
    /// Whether this runtime uses mount-mask sandboxing (such as Linux `bwrap`) when OS
    /// Unix-socket path filtering is unavailable, requiring absent-path deny pruning and sibling
    /// directory masks.
    pub uses_mount_mask_sandbox: bool,
    /// Whether pruning absent mount-mask denies preserves `spec.policy.allow` and
    /// `PermissionMode::AcceptEdits` instead of narrowing them to approval-bridge mode
    /// (`TASK-333.92`). Defaults to `false` (fail-closed: narrows to `Ask` with empty allowlist,
    /// as Claude requires). Set to `true` only for mount-mask runtimes (such as Codex) without a
    /// catch-all tool approval bridge that use `policy.allow` and `AcceptEdits` as binary
    /// shell/write capability gates while relying on pre-created `bwrap` directory masks for
    /// confinement.
    pub keeps_allow_on_mount_mask_prune: bool,
    /// Whether this runtime's sandbox requires explicit read-only directory mounts (e.g.
    /// `--add-dir`) for `agent-os`, the office socket folder, and host Rust toolchain caches.
    pub needs_explicit_sandbox_ro_dirs: bool,
    /// Runtime-dir relative filename of a file-backed sandbox/permission settings artifact
    /// planned by `plan_session` (e.g. `Some("claude-settings.json")`), so host-side live
    /// worktree sandbox refreshes can rewrite it atomically without branching on runtime IDs
    /// (`TASK-160`).
    pub sandbox_settings_file: Option<&'static str>,
    /// Whether this runtime is wrapped in an office-owned outer OS sandbox when host-native
    /// socket path filtering is unavailable (`T-A681`).
    pub uses_outer_os_sandbox: bool,
    /// Vendor CLI flag (e.g. `Some("--sandbox")`) stripped from `LaunchPlan::args` when the
    /// office-owned outer OS sandbox wraps the runtime process.
    pub outer_sandbox_superseded_flag: Option<&'static str>,
    /// Credential file paths relative to `host_config_subdir` that the runtime process itself
    /// must read (mounted read-only inside the ephemeral config overlay) when host subscription
    /// auth is active under an outer OS sandbox (remaining denied in tool-approval `policy.deny`).
    pub outer_sandbox_required_config_files: &'static [&'static str],
    /// `runtime_dir`-relative state subdirectory shadowed by an ephemeral overlay when running
    /// under an outer OS sandbox without host subscription auth (e.g. `Some("gemini")`).
    pub outer_sandbox_isolated_state_rel: Option<&'static str>,
    /// Subdirectories relative to the runtime state directory persisted inside the agent's own
    /// `<home>/<host_config_subdir>/` on writable presets (e.g. `brain`, `conversations`) so
    /// per-agent resume and transcript export work without ever writing to the host config dir.
    pub outer_sandbox_persist_subdirs: &'static [&'static str],
}

/// Workspace-relative operator execpolicy folder managed by a runtime adapter (`TASK-80.1`).
///
/// Before launching a built-in operator session, the office verifies each path in `ancestor_dirs`
/// and `rules_dir` is a real directory (unlinking any symlink or file) and removes every entry
/// inside `rules_dir` other than the regular file `office_rules_file`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorRulesLayout {
    /// Workspace-relative parent folders checked in order before descending into `rules_dir`.
    pub ancestor_dirs: &'static [&'static str],
    /// Workspace-relative folder holding operator execpolicy rule files.
    pub rules_dir: &'static str,
    /// Regular filename preserved inside `rules_dir` (rewritten by the launch plan).
    pub office_rules_file: &'static str,
}

/// One runtime's adapter: a **stateless** factory. It never spawns and never does I/O.
///
/// Everything it needs comes in as arguments, so one instance serves every session and
/// every thread (hence `Send + Sync`).
pub trait AgentRuntime: Send + Sync {
    /// This runtime's id.
    fn id(&self) -> RuntimeId;

    /// The binary's usual name (e.g. `claude`), for discovering it on the user's `PATH` once
    /// at preflight. After that the office runs it by its recorded real path.
    fn binary_name(&self) -> &'static str;

    /// What this runtime can and can't do. The same for every session.
    fn capabilities(&self) -> Capabilities;

    /// Plans a headless session (new or resumed) and makes the [`Session`] that will speak
    /// its protocol over the spawned process's pipes.
    ///
    /// **Enforce, drop or refuse**, as [`Capabilities`] sorts the spec's parts: a droppable
    /// restriction it can't enforce (a sandbox list, the deny rules, the tool allowlist) is
    /// dropped, with its `enforces_*` field `false`, so the office has already decided,
    /// before calling this, whether to run without it; a grant it can't express is dropped;
    /// anything else it can't do, it refuses ([`PlanError`]). It never drops a restriction
    /// its capabilities say it enforces. It applies the policy's `allow` rules only if
    /// [`SessionSpec::keeps_allow_rules`] says so, and the permission mode
    /// [`SessionSpec::effective_permission_mode`] gives: when a deny-like restriction is
    /// dropped, every allow goes too, the implicit one in accepting edits included (deny wins
    /// over allow).
    ///
    /// It always adds [`LaunchContext::tmpdir`] as a writable root.
    fn plan_session(
        &self,
        spec: &SessionSpec,
        ctx: &LaunchContext,
    ) -> Result<(LaunchPlan, Box<dyn Session>), PlanError>;

    /// Plans a take-over: the same session, resumed in the runtime's own interactive UI on a
    /// pseudo-terminal of `cols` × `rows`, for a person to work in. Its bytes go to the person,
    /// so there's no [`Session`]. Refuses a one-off.
    fn plan_take_over(
        &self,
        spec: &SessionSpec,
        ctx: &LaunchContext,
        cols: u16,
        rows: u16,
    ) -> Result<LaunchPlan, PlanError>;

    /// Plans a probe, or `None` when the adapter has no plan for it: a probe it documents as
    /// optional for its runtime (e.g. no quota probe where quota comes in-stream), or one it
    /// doesn't know. The office treats `None` for a probe it requires as the runtime being
    /// unusable, never as "skip it", so this fails closed.
    fn plan_probe(&self, probe: Probe, ctx: &ProbeContext) -> Option<ProbeRun>;

    /// Reads a one-shot probe's output ([`ProbeRun::OneShot`]). Pure: the same output always
    /// gives the same result. (A conversation's result comes from its own session.)
    fn parse_probe(&self, probe: Probe, out: &ProbeOutput) -> ProbeResult;

    /// Whether `reply`, the final assistant reply text of a turn, is this runtime's in-band
    /// signal that its provider credentials have expired (a runtime that reports a rejected
    /// sign-in as the turn's answer rather than as a failed turn). The office then treats
    /// the turn as failed for expired credentials instead of delivering the text.
    ///
    /// Pure, no I/O: the same text always gives the same answer. It recognises only the
    /// runtime's own short error forms, never prose that merely mentions them. The default,
    /// for a runtime that reports expired credentials out of band, is `false`.
    fn reply_signals_auth_expired(&self, reply: &str) -> bool {
        let _ = reply;
        false
    }

    /// Alternate provider/driver aliases that resolve to this runtime, matched ASCII
    /// case-insensitively (e.g. `["anthropic", "claude-code"]` for `claude`).
    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    /// Host-home configuration, credential denial, and sandbox profile for this runtime.
    fn host_profile(&self) -> RuntimeHostProfile {
        RuntimeHostProfile::default()
    }

    /// Workspace-relative operator execpolicy folder that the office cleans before operator
    /// launches, if this runtime loads project-level operator rules from the workspace.
    fn operator_rules_layout(&self) -> Option<OperatorRulesLayout> {
        None
    }

    /// Non-secret base-URL environment variable name for a custom connection endpoint, if any.
    fn endpoint_env_var(&self) -> Option<&'static str> {
        None
    }

    /// Allowlisted auth environment variable name for an enrolled credential secret.
    fn auth_env_var(&self, subscription_cli: bool, secret: &str) -> Option<&'static str> {
        let _ = (subscription_cli, secret);
        None
    }

    /// Sans-I/O conversation transcript parser and layout descriptor for this runtime, if any.
    fn transcript_parser(&self) -> Option<&dyn TranscriptParser> {
        None
    }

    /// Most bytes of a session's opening message the runtime's CLI reads whole, when it
    /// silently cuts longer ones; the office trims an imported conversation to fit
    /// (`TASK-391.1`). `None` means no limit below the office's own.
    fn max_opening_bytes(&self) -> Option<usize> {
        None
    }

    /// Sans-I/O strict tool-less prompt adapter for watcher and summary runs (`WATCH-4`), if
    /// this runtime supports a true zero-tool/zero-file CLI mode. Returns `None` (fail closed)
    /// for runtimes that cannot disable all file and tool access.
    fn toolless_prompt(&self) -> Option<&dyn ToollessPromptAdapter> {
        None
    }
}

/// Why an adapter couldn't plan a launch.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlanError {
    /// This runtime can't do what was asked at all (e.g. take over a runtime with no
    /// interactive UI, or a permission mode it doesn't know). The text names the feature.
    Unsupported(&'static str),
    /// The spec or context can't be honoured as given (e.g. a one-off asked to take over, a
    /// new Claude session without [`LaunchContext::new_session_id`], an agent name the
    /// runtime can't use). The text says what's wrong; it never quotes a secret.
    InvalidSpec(String),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlanError::Unsupported(what) => write!(f, "not supported by this runtime: {what}"),
            PlanError::InvalidSpec(why) => write!(f, "invalid session spec: {why}"),
        }
    }
}

impl std::error::Error for PlanError {}
