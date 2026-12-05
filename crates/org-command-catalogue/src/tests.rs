//! Contract tests for the pure declarative `agent-os` command catalogue (`TASK-254`).

use org_command::{Field, IfMatch, MutationPolicy, Type, CATALOGUE_LIMIT};

use crate::shared::DIRECTORY_CARD_FIELDS;
use crate::{catalogue_table, rows, runtime_table, table, POLICY_OVERRIDES, REVISION_SOURCES};

#[test]
fn command_table_passes_all_org_command_contract_checks() {
    let live = table();
    org_command::testkit::check_rows(&live);
    assert_eq!(
        live.rows().len(),
        rows().iter().map(|r| r.len()).sum::<usize>()
    );
    assert_eq!(
        live.rows().len(),
        153,
        "the agent-os catalogue has 153 commands"
    );
}

#[test]
fn runtime_table_and_catalogue_table_match_checked_table_and_build_once() {
    let checked = table();
    let runtime = runtime_table();
    assert_eq!(runtime.rows(), checked.rows());
    assert!(std::ptr::eq(runtime, runtime_table()));
    let cloned = catalogue_table();
    assert_eq!(cloned.rows(), checked.rows());
    assert_eq!(cloned.catalogue(), checked.catalogue());
}

#[test]
fn root_catalogue_stays_well_under_catalogue_limit() {
    let live = table();
    let catalogue = live.catalogue();
    assert!(
        catalogue.len() <= CATALOGUE_LIMIT,
        "root catalogue is {} bytes; limit is {CATALOGUE_LIMIT}",
        catalogue.len()
    );
    assert!(
        catalogue.len() <= 3800,
        "expected root catalogue comfortably below {CATALOGUE_LIMIT} bytes, got {}",
        catalogue.len()
    );
}

#[test]
fn aliases_expand_cleanly_without_touching_unrelated_commands() {
    let live = runtime_table();
    let words =
        |line: &str| -> Vec<String> { line.split_whitespace().map(str::to_owned).collect() };
    for (line, expected) in [
        ("who --team Core", "directory list --team Core"),
        ("context --format yaml", "session context --format yaml"),
        (
            "resume --fields identity",
            "session resume --fields identity",
        ),
        ("me --format compact", "session resume --format compact"),
        ("task-note add --task T-A1", "note add --task T-A1"),
        ("task note add --task T-A1", "note add --task T-A1"),
        ("who --help", "directory list --help"),
        ("context --schema", "session context --schema"),
        ("resume --help", "session resume --help"),
        ("me --schema", "session resume --schema"),
    ] {
        assert_eq!(
            live.expand(&words(line)).as_ref(),
            words(expected),
            "{line}"
        );
    }
    for line in [
        "task list",
        "session context",
        "msg send --to who --body context",
        "",
    ] {
        let args = words(line);
        assert_eq!(live.expand(&args).as_ref(), args.as_slice(), "{line}");
    }
}

#[test]
fn directory_card_presence_enum_covers_all_member_presence_variants() {
    let presence_field = DIRECTORY_CARD_FIELDS
        .iter()
        .find(|f| f.name == "presence")
        .expect("presence field in DIRECTORY_CARD_FIELDS");
    let allowed = match presence_field.ty {
        Type::Enum(values) => values,
        other => panic!("expected Type::Enum for presence, got {other:?}"),
    };
    let variants = [
        org_proto::directory::MemberPresence::Online,
        org_proto::directory::MemberPresence::Available,
        org_proto::directory::MemberPresence::Busy,
        org_proto::directory::MemberPresence::Idle,
        org_proto::directory::MemberPresence::NeedsYou,
        org_proto::directory::MemberPresence::WaitingForAnswer,
        org_proto::directory::MemberPresence::Paused,
        org_proto::directory::MemberPresence::UnableToRun,
        org_proto::directory::MemberPresence::WithYou,
        org_proto::directory::MemberPresence::Asleep,
        org_proto::directory::MemberPresence::Offline,
        org_proto::directory::MemberPresence::Unknown,
    ];
    assert_eq!(
        allowed.len(),
        variants.len(),
        "DIRECTORY_CARD_FIELDS presence enum must match MemberPresence variants 1:1"
    );
    for variant in variants {
        let wire = serde_json::to_value(variant).unwrap();
        let wire_str = wire.as_str().unwrap();
        assert!(
            allowed.contains(&wire_str),
            "DIRECTORY_CARD_FIELDS presence enum missing `{wire_str}`"
        );
    }
}

#[test]
fn mutation_policy_classifies_every_command_and_every_override_targets_a_live_row() {
    let live = table();
    for override_entry in POLICY_OVERRIDES {
        assert!(
            live.find(override_entry.resource, override_entry.verb)
                .is_some(),
            "policy override `{} {}` names no live command",
            override_entry.resource,
            override_entry.verb
        );
    }
    for (resource, verb) in [
        ("suggestion", "create"),
        ("suggestion", "withdraw"),
        ("ui", "present"),
        ("status", "set"),
        ("status", "clear"),
        ("note", "add"),
        ("note", "update"),
        ("note", "remove"),
        ("msg", "reply"),
    ] {
        assert_eq!(
            live.mutation_policy_by_name(resource, verb),
            Some(MutationPolicy::AutoSafe),
            "`{resource} {verb}` must be AutoSafe"
        );
    }
    for (resource, verb) in [
        ("repo", "push"),
        ("agent", "clear-stall"),
        ("agent", "execution-set"),
        ("agent", "approve"),
        ("agent", "revoke"),
        ("agent", "sessions"),
        ("member", "set-hiring"),
    ] {
        assert_eq!(
            live.mutation_policy_by_name(resource, verb),
            Some(MutationPolicy::ForbiddenForAgent),
            "`{resource} {verb}` must be ForbiddenForAgent"
        );
    }
    for (resource, verb) in [
        ("task", "create"),
        ("task", "update"),
        ("team", "create"),
        ("project", "add-team"),
        ("project", "remove-team"),
        ("channel", "create"),
        ("process", "create"),
        ("hr", "hire"),
    ] {
        assert_eq!(
            live.mutation_policy_by_name(resource, verb),
            Some(MutationPolicy::ConfirmRequired),
            "`{resource} {verb}` must be ConfirmRequired"
        );
    }
    for (resource, verb) in [
        ("cost", "query"),
        ("cost", "prices"),
        ("cost", "subscription-usage"),
        ("budget", "list"),
        ("budget", "inspect"),
        ("provider", "list"),
        ("provider", "quota"),
        ("model-profile", "list"),
        ("office", "list"),
        ("office", "sync-status"),
        ("inbox", "list"),
        ("msg", "watch"),
        ("session", "list"),
        ("agent", "readiness"),
        ("agent", "execution-get"),
        ("suggestion", "list"),
        ("suggestion", "inspect"),
        ("search", "query"),
    ] {
        assert_eq!(
            live.mutation_policy_by_name(resource, verb),
            Some(MutationPolicy::ReadOnly),
            "`{resource} {verb}` must be ReadOnly"
        );
    }
    assert_eq!(
        live.mutation_policy_for_call("tasks.create"),
        Some(MutationPolicy::ConfirmRequired)
    );
    assert_eq!(
        live.mutation_policy_for_call("suggestion.create"),
        Some(MutationPolicy::AutoSafe)
    );
    assert_eq!(
        live.mutation_policy_for_call("ui.present"),
        Some(MutationPolicy::AutoSafe)
    );
    assert_eq!(
        live.mutation_policy_for_call("git.push"),
        Some(MutationPolicy::ForbiddenForAgent)
    );
    assert_eq!(
        live.mutation_policy_for_call("member.session_clear_stall"),
        Some(MutationPolicy::ForbiddenForAgent)
    );
}

#[test]
fn clear_stall_and_recovery_next_action_schema_invariants() {
    let live = table();

    let clear_stall = live
        .find("agent", "clear-stall")
        .expect("agent clear-stall row");
    assert_eq!(clear_stall.call, "member.session_clear_stall");
    assert_eq!(
        clear_stall.kind,
        org_command::Kind::Write {
            ack: org_command::Ack::Committed,
            if_match: org_command::IfMatch::No,
        }
    );
    assert!(
        clear_stall
            .input
            .iter()
            .any(|f| f.name == "member" && f.required),
        "agent clear-stall must require --member"
    );
    for expected in ["employee_id", "state", "stall_locked", "recovery_required"] {
        assert!(
            clear_stall.output.iter().any(|f| f.name == expected),
            "agent clear-stall output missing `{expected}`"
        );
    }

    for (resource, verb) in [("session", "inspect"), ("agent", "inspect")] {
        let cmd = live
            .find(resource, verb)
            .unwrap_or_else(|| panic!("missing `{resource} {verb}`"));
        let next_action = cmd
            .output
            .iter()
            .find(|f| f.name == "next_action")
            .unwrap_or_else(|| panic!("`{resource} {verb}` output must document next_action"));
        assert!(
            !next_action.required,
            "`{resource} {verb}` next_action must be optional"
        );
        assert!(matches!(next_action.ty, Type::String));
    }

    let person_inspect = live.find("person", "inspect").expect("person inspect");
    assert!(
        person_inspect
            .output
            .iter()
            .all(|f| f.name != "next_action"),
        "person inspect must not expose agent recovery next_action"
    );
}

fn type_exposes_revision(ty: &Type) -> bool {
    match ty {
        Type::Object(nested) => fields_expose_revision(nested),
        Type::List(inner) => type_exposes_revision(inner),
        _ => false,
    }
}

fn fields_expose_revision(fields: &[Field]) -> bool {
    fields.iter().any(|field| {
        (matches!(field.name, "revision" | "version") && matches!(field.ty, Type::Integer))
            || type_exposes_revision(&field.ty)
    })
}

#[test]
fn every_if_match_command_names_a_real_read_that_returns_its_revision() {
    let live = table();
    let mut revisioned_count = 0usize;

    for row in live.rows() {
        if row.if_match() == IfMatch::No {
            continue;
        }
        revisioned_count += 1;
        let reads = live.revision_reads(row);
        assert!(
            !reads.is_empty(),
            "`{} {}` accepts/requires --if-match but has no revision read command",
            row.resource,
            row.verb
        );
        for (read_resource, read_verb) in &reads {
            let read_cmd = live.find(read_resource, read_verb).unwrap_or_else(|| {
                panic!(
                    "`{} {}` revision read `{read_resource} {read_verb}` does not exist in table",
                    row.resource, row.verb
                )
            });
            assert!(
                fields_expose_revision(read_cmd.output),
                "`{} {}` revision read `{read_resource} {read_verb}` output schema exposes no integer revision/version field",
                row.resource,
                row.verb
            );
        }
        let with_prog = live
            .if_match_read_hint(Some("agentic-org"), row)
            .expect("hint present");
        let without_prog = live.if_match_read_hint(None, row).expect("hint present");
        for (read_resource, read_verb) in &reads {
            assert!(
                with_prog.contains(&format!("`agentic-org {read_resource} {read_verb}`")),
                "hint for `{} {}` missing read command: {with_prog}",
                row.resource,
                row.verb
            );
            assert!(
                without_prog.contains(&format!("`{read_resource} {read_verb}`")),
                "programless hint for `{} {}` missing read command: {without_prog}",
                row.resource,
                row.verb
            );
        }
    }
    assert!(
        revisioned_count >= 30,
        "expected >= 30 revisioned rows, got {revisioned_count}"
    );

    // Every explicit override must target a live revisioned row and every declared read must exist
    // and expose an integer revision/version (no silent drops).
    for source in REVISION_SOURCES {
        let cmd = live.find(source.resource, source.verb).unwrap_or_else(|| {
            panic!(
                "override `{}` `{}` not in table",
                source.resource, source.verb
            )
        });
        assert_ne!(
            cmd.if_match(),
            IfMatch::No,
            "override `{}` `{}` must target a command with IfMatch::Required or IfMatch::Optional",
            source.resource,
            source.verb
        );
        assert!(!source.reads.is_empty());
        for (read_resource, read_verb) in source.reads {
            let read_cmd = live.find(read_resource, read_verb).unwrap_or_else(|| {
                panic!(
                    "override `{}` `{}` names missing read `{read_resource} {read_verb}`",
                    source.resource, source.verb
                )
            });
            assert!(
                fields_expose_revision(read_cmd.output),
                "override `{}` `{}` read `{read_resource} {read_verb}` exposes no revision/version",
                source.resource,
                source.verb
            );
        }
    }
}
