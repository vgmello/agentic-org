//! `office sync-status`.

use clap::Args;
use clap_complete::engine::ArgValueCompleter;
use org_cli_shell::context::ExecutionContext;

use crate::args::{InstanceArgs, LoginArgs, OrgArg};
use crate::completers;
use crate::error::CliError;
use crate::selection;
use crate::view::{self, column, Column, Show};

pub(super) const EXAMPLES: &str = "Examples:\n  agentic-org office sync-status\n  agentic-org office sync-status --org <org-id> --json";

#[derive(Args, Debug)]
pub(crate) struct SyncStatusArgs {
    /// The office to report on [default: this host's office]
    #[arg(long, value_name = "OFFICE_ID", add = ArgValueCompleter::new(completers::offices))]
    pub(super) office: Option<String>,
    #[command(flatten)]
    pub(super) org: OrgArg,
    #[command(flatten)]
    pub(super) instance: InstanceArgs,
    #[command(flatten)]
    pub(super) login: LoginArgs,
}

const FIELDS: [Column; 13] = [
    column("local_office", "local_office", Show::Id),
    column("hq_office", "hq_office", Show::Plain),
    column("org_id", "org_id", Show::Dim),
    column("epoch", "epoch", Show::Plain),
    column("seq", "seq", Show::Plain),
    column("highest_epoch", "highest_epoch", Show::Plain),
    column("protocol_level", "protocol_level", Show::Dim),
    column(
        "initial_snapshot_required",
        "initial_snapshot_required",
        Show::Plain,
    ),
    column("restore_pending", "restore_pending", Show::Plain),
    column("pending_work_count", "pending_work_count", Show::Plain),
    column("quarantined_work_count", "quarantined_work", Show::Count),
    column("quarantined_work", "quarantined_work_items", Show::Plain),
    column(
        "pending_message_count",
        "pending_message_count",
        Show::Plain,
    ),
];

pub(super) fn run(
    args: SyncStatusArgs,
    remote: &crate::host::RemoteFlags,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let target = selection::select(args.instance.name.as_deref(), args.office.as_deref())?;
    let auth = remote.auth(args.login.login.as_deref(), args.instance.name.is_some(), ctx);
    let status = org_host_setup::office_sync_status(
        target.instance(),
        &auth,
        args.org.org.as_deref(),
        target.office(),
    )?;
    render(&status, ctx)
}

fn render(
    status: &org_proto::federation::OfficeSyncStatusResult,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let json = view::json(status)?;
    let mut shown = json.clone();
    if !status.quarantined_work.is_empty() {
        let summary = status
            .quarantined_work
            .iter()
            .map(|entry| format!("#{} {}: {}", entry.ordinal, entry.task_id, entry.reason))
            .collect::<Vec<_>>()
            .join("; ");
        if let Some(map) = shown.as_object_mut() {
            map.insert(
                "quarantined_work_items".to_owned(),
                serde_json::Value::String(summary),
            );
        }
    }
    view::detail(ctx, &shown, &json, "local_office", &FIELDS)
}

#[cfg(test)]
mod tests {
    use org_cli_shell::context::testing::{captured, tty};
    use org_cli_shell::context::Modes;
    use org_cli_shell::terminal::Terminal;
    use org_proto::federation::{OfficeSyncStatusResult, QuarantinedWorkEntry};
    use serde_json::Value;

    use super::render;

    fn sample_status(quarantined_work: Vec<QuarantinedWorkEntry>) -> OfficeSyncStatusResult {
        OfficeSyncStatusResult {
            org_id: "org-1".to_owned(),
            local_office: "office-sat".to_owned(),
            hq_office: "office-hq".to_owned(),
            epoch: 1,
            seq: 4,
            highest_epoch: 1,
            protocol_level: 1,
            restore_pending: false,
            initial_snapshot_required: false,
            pending_work_count: 0,
            quarantined_work,
            pending_message_count: 0,
        }
    }

    #[test]
    fn human_detail_renders_quarantined_work_entries_and_leaves_json_unchanged() {
        let status = sample_status(vec![QuarantinedWorkEntry {
            ordinal: 7,
            task_id: "01a23582-017d-749b-b5ba-769d447293e9".to_owned(),
            reason: "single replicated file exceeds org-sync event payload limit".to_owned(),
        }]);

        let (mut ctx, out) = captured(Modes::default(), tty(Some(120)), &[("NO_COLOR", "1")]);
        render(&status, &mut ctx).unwrap();
        let tty_out = out.stdout.text();
        assert!(tty_out.contains("QUARANTINED_WORK_COUNT"), "{tty_out}");
        assert!(tty_out.contains("QUARANTINED_WORK "), "{tty_out}");
        assert!(
            tty_out.contains("01a23582-017d-749b-b5ba-769d447293e9"),
            "{tty_out}"
        );
        assert!(
            tty_out.contains("single replicated file exceeds org-sync event payload limit"),
            "{tty_out}"
        );

        let (mut ctx, out) = captured(Modes::default(), Terminal::piped(), &[]);
        render(&status, &mut ctx).unwrap();
        let tsv_out = out.stdout.text();
        assert!(tsv_out.contains("quarantined_work_count\t1\n"), "{tsv_out}");
        assert!(
            tsv_out.contains("01a23582-017d-749b-b5ba-769d447293e9"),
            "{tsv_out}"
        );
        assert!(
            tsv_out.contains("single replicated file exceeds org-sync event payload limit"),
            "{tsv_out}"
        );

        let (mut ctx, out) = captured(
            Modes {
                json: true,
                ..Modes::default()
            },
            Terminal::piped(),
            &[],
        );
        render(&status, &mut ctx).unwrap();
        let parsed: Value = serde_json::from_str(&out.stdout.text()).unwrap();
        assert_eq!(parsed, serde_json::to_value(&status).unwrap());
        assert!(parsed.get("quarantined_work_items").is_none());
    }

    #[test]
    fn human_detail_omits_quarantined_work_items_line_when_empty() {
        let status = sample_status(Vec::new());
        let (mut ctx, out) = captured(Modes::default(), Terminal::piped(), &[]);
        render(&status, &mut ctx).unwrap();
        let tsv_out = out.stdout.text();
        assert!(tsv_out.contains("quarantined_work_count\t0\n"), "{tsv_out}");
        assert!(!tsv_out.contains("quarantined_work\t"), "{tsv_out}");
    }
}
