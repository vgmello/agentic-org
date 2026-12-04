//! Stderr-only notices for signed-in external agent workspaces.
use std::io::Write;

use org_command::CommandTable;

use super::store::WorkspaceState;
use crate::runtime::office::BoundOffice;

pub(crate) fn eligible(table: &CommandTable, args: &[String]) -> bool {
    let Some((resource, verb)) = args.first().zip(args.get(1)) else {
        return false;
    };
    let Some(command) = table.find(resource, verb) else {
        return false;
    };
    let mut rest = args[2..].iter();
    while let Some(arg) = rest.next() {
        if matches!(
            arg.as_str(),
            "--help" | "-h" | "--schema" | "--version" | "-V"
        ) {
            return false;
        }
        if let Some(flag) = arg.strip_prefix("--") {
            if command.flag_takes_value(flag) == Some(true) {
                rest.next();
            }
        }
    }
    true
}

pub(crate) fn onboard(office: &BoundOffice, stderr: &mut dyn Write) {
    let Some(dir) = office.external_state() else {
        return;
    };
    let state = WorkspaceState::at(dir.to_path_buf());
    let Ok(Some(binding)) = state.read_binding() else {
        return;
    };
    let previous = state.notice_session_matches(&binding.session_id);
    if matches!(previous, Ok(true)) {
        return;
    }
    if writeln!(stderr, "External sessions are never auto-woken. Run agent-os resume.\nKeep agent-os msg watch running. Lease expires at {}.", binding.lease_expires_at).is_ok()
        && matches!(previous, Ok(false))
    {
        let _ = state.write_notice_session(&binding.session_id);
    }
}

pub(crate) fn unread(office: &BoundOffice, args: &[String], stderr: &mut dyn Write) {
    if office.external_state().is_none()
        || matches!(args, [resource, verb, ..] if resource == "msg" && verb == "inbox")
    {
        return;
    }
    match office.last_waiting_messages() {
        Some(1) => {
            let _ = writeln!(stderr, "1 unread message — agent-os msg inbox");
        }
        Some(n) if n > 1 => {
            let _ = writeln!(stderr, "{n} unread messages — agent-os msg inbox");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::auth::store::{WorkspaceBinding, WorkspaceState};
    use crate::runtime::binding::Binding;

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn binding(session_id: &str) -> WorkspaceBinding {
        WorkspaceBinding {
            version: 1,
            workspace_root: "/tmp/ws".into(),
            office_id: "0193a5c0-0000-7000-8000-000000000001".into(),
            socket: Some("/tmp/office.sock".into()),
            runtime_dir: None,
            member_id: "0193a5c0-0000-7000-8000-000000000002".into(),
            handle: Some("ada".into()),
            session_id: session_id.into(),
            lease_expires_at: "2099-01-01T00:00:00.000Z".into(),
        }
    }

    #[test]
    fn eligible_skips_help_schema_version_and_unknown_commands() {
        let table = org_command_catalogue::runtime_table();
        assert!(!eligible(table, &strs(&[])));
        assert!(!eligible(table, &strs(&["--help"])));
        assert!(!eligible(table, &strs(&["--version"])));
        assert!(!eligible(table, &strs(&["-V"])));
        assert!(!eligible(table, &strs(&["directory"])));
        assert!(!eligible(table, &strs(&["directory", "list", "--help"])));
        assert!(!eligible(table, &strs(&["directory", "list", "-h"])));
        assert!(!eligible(table, &strs(&["directory", "list", "--schema"])));
        assert!(!eligible(table, &strs(&["directory", "list", "--version"])));
        assert!(eligible(table, &strs(&["directory", "list"])));
        assert!(eligible(
            table,
            &strs(&["task", "comment", "--task", "T-A1", "--body", "--help"])
        ));
    }

    #[test]
    fn onboard_emits_once_per_session_and_again_on_new_session() {
        let tmp = tempfile::tempdir().unwrap();
        let state = WorkspaceState::at(tmp.path().join("ws"));
        state.ensure().unwrap();
        state.write_binding(&binding("ext-1")).unwrap();
        let office = BoundOffice::new(Binding {
            external_state: Some(state.dir().to_path_buf()),
            ..Binding::default()
        });

        let mut first = Vec::new();
        onboard(&office, &mut first);
        let first_text = String::from_utf8(first).unwrap();
        assert!(first_text.contains("never auto-woken"));
        assert!(first_text.contains("agent-os resume"));
        assert!(first_text.contains("agent-os msg watch"));
        assert!(first_text.contains("2099-01-01T00:00:00.000Z"));

        let mut second = Vec::new();
        onboard(&office, &mut second);
        assert!(second.is_empty());

        state.write_binding(&binding("ext-2")).unwrap();
        let mut rotated = Vec::new();
        onboard(&office, &mut rotated);
        assert!(String::from_utf8(rotated)
            .unwrap()
            .contains("never auto-woken"));

        let mut rotated_second = Vec::new();
        onboard(&office, &mut rotated_second);
        assert!(rotated_second.is_empty());

        // A managed session without external_state never emits the brief.
        let managed = BoundOffice::new(Binding::default());
        let mut managed_err = Vec::new();
        onboard(&managed, &mut managed_err);
        assert!(managed_err.is_empty());
    }
}
