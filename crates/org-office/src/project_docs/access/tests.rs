//! These policy tests compile with only the three directory lookups, without a store or
//! document content. Broadening the policy back to a family engine breaks this fixture.

use org_proto::docs::DOC_REF_MAX_BYTES;
use org_proto::{ApiError, ErrorCode};
use org_store::{Refusal, StoreError};

use super::{authorize, Denied, DocsAccess, PROJECT_NOT_FOUND};
use crate::organization::records::{EmployeeKind, EmployeeStatus};
use crate::project_docs::testkit::access_view::{id, AccessView};

fn refusal(result: Result<super::Authorized, Denied>) -> ApiError {
    match result.unwrap_err() {
        Denied::Refused(error) => error,
        Denied::Storage(error) => panic!("unexpected storage error: {error}"),
    }
}

#[test]
fn inactive_and_unknown_callers_stop_before_project_validation_or_lookup() {
    for status in [EmployeeStatus::Paused, EmployeeStatus::Inactive] {
        let mut view = AccessView::new();
        view.caller.status = status;
        let error = refusal(authorize(
            &view,
            view.caller.id.as_str(),
            "",
            DocsAccess::Read,
        ));
        assert_eq!(error.code, ErrorCode::NotAuthorized);
        assert_eq!(
            error.message,
            "only an active employee may use project documentation"
        );
        assert_eq!(*view.calls.borrow(), ["employee"]);
    }
    let mut view = AccessView::new();
    view.employee_present = false;
    let error = refusal(authorize(
        &view,
        view.caller.id.as_str(),
        "",
        DocsAccess::Read,
    ));
    assert_eq!(error.code, ErrorCode::NotAuthorized);
    assert_eq!(
        error.message,
        "the caller is not an employee of this organization"
    );
    assert_eq!(*view.calls.borrow(), ["employee"]);

    view.calls.borrow_mut().clear();
    assert_eq!(
        refusal(authorize(&view, "../bad", "", DocsAccess::Read)),
        error
    );
    assert!(view.calls.borrow().is_empty());
}

#[test]
fn invalid_project_references_stop_after_the_active_caller_check() {
    for reference in ["   ".to_owned(), "é".repeat(DOC_REF_MAX_BYTES / 2 + 1)] {
        let view = AccessView::new();
        let error = refusal(authorize(
            &view,
            view.caller.id.as_str(),
            &reference,
            DocsAccess::Read,
        ));
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(*view.calls.borrow(), ["employee"]);
    }
}

#[test]
fn agents_belong_through_the_home_team_or_an_ancestor_as_owner_or_contributor() {
    for team in [id(1), id(2)] {
        for as_owner in [true, false] {
            let mut view = AccessView::new();
            let project = view.project.as_mut().unwrap();
            project.owner_team_id = if as_owner { team.clone() } else { id(9) };
            project.contributing_team_ids = if as_owner {
                Vec::new()
            } else {
                vec![team.clone()]
            };
            let authorized =
                authorize(&view, view.caller.id.as_str(), "P-1", DocsAccess::Write).unwrap();
            assert_eq!(authorized.project.id, id(3));
            assert_eq!(*view.calls.borrow(), ["employee", "project", "team_chain"]);
        }
    }
}

#[test]
fn people_read_and_write_without_a_team_lookup_and_references_are_trimmed() {
    let mut view = AccessView::new();
    view.caller.kind = EmployeeKind::Person;
    view.fail_on = Some("team_chain");
    view.project.as_mut().unwrap().owner_team_id = id(9);
    for access in [DocsAccess::Read, DocsAccess::Write] {
        authorize(&view, view.caller.id.as_str(), "  P-1  ", access).unwrap();
    }
    assert_eq!(
        *view.calls.borrow(),
        ["employee", "project", "employee", "project"]
    );
    assert_eq!(*view.references.borrow(), ["P-1", "P-1"]);
}

#[test]
fn missing_hidden_and_broken_chain_projects_have_the_same_not_found_response() {
    let expected = ApiError::new(ErrorCode::NotFound, PROJECT_NOT_FOUND);
    let mut missing = AccessView::new();
    missing.project = None;
    let mut hidden = AccessView::new();
    hidden.project.as_mut().unwrap().owner_team_id = id(9);
    // Visibility must win over the archived-write error, which would disclose existence.
    hidden.project.as_mut().unwrap().archived = true;
    let mut broken = AccessView::new();
    broken.chain = None;
    for view in [missing, hidden, broken] {
        for access in [DocsAccess::Read, DocsAccess::Write] {
            assert_eq!(
                refusal(authorize(&view, view.caller.id.as_str(), "P-1", access)),
                expected,
            );
        }
    }
}

#[test]
fn archived_projects_remain_readable_and_refuse_writes() {
    let mut view = AccessView::new();
    view.project.as_mut().unwrap().archived = true;
    authorize(&view, view.caller.id.as_str(), "P-1", DocsAccess::Read).unwrap();
    let error = refusal(authorize(
        &view,
        view.caller.id.as_str(),
        "P-1",
        DocsAccess::Write,
    ));
    assert_eq!(error.code, ErrorCode::NotAuthorized);
    assert_eq!(
        error.message,
        "the project is archived: its documentation is read-only"
    );
}

#[test]
fn directory_storage_failures_abort_instead_of_becoming_recorded_refusals() {
    for operation in ["employee", "project", "team_chain"] {
        let mut view = AccessView::new();
        view.fail_on = Some(operation);
        let error = authorize(&view, view.caller.id.as_str(), "P-1", DocsAccess::Read).unwrap_err();
        assert!(matches!(error, Denied::Storage(_)));
        assert!(matches!(
            error.into_refusal(),
            Refusal::Invalid(StoreError::Engine(_))
        ));
        assert_eq!(view.calls.borrow().last(), Some(&operation));
    }
}
