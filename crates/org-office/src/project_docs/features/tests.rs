//! Run production feature decisions using only documentation content and access ports.

use std::cell::Cell;

use base64::Engine as _;
use org_docs::project_tree::ops as tree_ops;
use org_proto::docs::{
    DocsCreateParams, DocsDeleteParams, DocsInspectParams, DocsPutMediaParams, DocsPutMediaResult,
    DocsWriteResult,
};
use org_proto::ErrorCode;
use org_store::{Ack, EngineError, Id, Refusal, StoreError};

use super::{put_media, run_read, run_write};
use crate::organization::records::{By, Employee, Meta};
use crate::project_docs::access::Denied;
use crate::project_docs::paths::DocPath;
use crate::project_docs::ports::{ProjectDocsAccessRead, ProjectDocsRead};
use crate::project_docs::records::{DocEntry, DocMedia, DocStatus, ProjectDoc};
use crate::project_docs::testkit::access_view::{id, AccessView, NOW};
use crate::projects::records::Project;

struct FeatureView {
    access: AccessView,
    doc: ProjectDoc,
    links: Vec<String>,
    content_reads: Cell<usize>,
    fail_content: bool,
}

impl FeatureView {
    fn new() -> Self {
        Self {
            access: AccessView::new(),
            doc: ProjectDoc {
                id: id(5),
                project_id: id(3),
                path: DocPath::parse("guides/setup.md").unwrap(),
                kind: "guide".into(),
                title: "Setup".into(),
                status: DocStatus::Draft,
                summary: None,
                owner_employee_id: None,
                body_markdown: "A small guide — with Unicode.".into(),
                meta: Meta::created(&By::Employee(id(4)), NOW),
            },
            links: Vec::new(),
            content_reads: Cell::new(0),
            fail_content: false,
        }
    }

    fn content_read(&self) -> Result<(), EngineError> {
        self.content_reads.set(self.content_reads.get() + 1);
        if self.fail_content {
            Err(EngineError::new("document storage unavailable"))
        } else {
            Ok(())
        }
    }

    fn create_params(&self) -> DocsCreateParams {
        DocsCreateParams {
            project: "P-1".into(),
            kind: "guide".into(),
            title: "Next steps".into(),
            path: Some("guides/next.md".into()),
            body_markdown: "Continue here.".into(),
            owner_employee_id: Some(self.access.caller.id.to_string()),
            ..Default::default()
        }
    }
}

impl ProjectDocsAccessRead for FeatureView {
    fn docs_employee(&self, id: &Id) -> Result<Option<Employee>, EngineError> {
        self.access.docs_employee(id)
    }

    fn docs_team_chain(&self, id: &Id) -> Result<Option<Vec<Id>>, EngineError> {
        self.access.docs_team_chain(id)
    }

    fn resolve_docs_project(&self, reference: &str) -> Result<Option<Project>, EngineError> {
        self.access.resolve_docs_project(reference)
    }
}

impl ProjectDocsRead for FeatureView {
    fn project_doc_entries(&self, project: &Id) -> Result<Vec<DocEntry>, EngineError> {
        self.content_read()?;
        assert_eq!(*project, self.doc.project_id);
        Ok(vec![self.doc.entry()])
    }

    fn project_doc(&self, id: &Id) -> Result<Option<ProjectDoc>, EngineError> {
        self.content_read()?;
        Ok((*id == self.doc.id).then(|| self.doc.clone()))
    }

    fn project_doc_media(&self, project: &Id) -> Result<Vec<DocMedia>, EngineError> {
        self.content_read()?;
        assert_eq!(*project, self.doc.project_id);
        Ok(Vec::new())
    }

    fn projects_with_docs(&self) -> Result<Vec<Id>, EngineError> {
        panic!("feature operations must not enumerate every project's documentation")
    }

    fn document_link_ids(&self, doc_id: &Id) -> Result<Vec<String>, EngineError> {
        self.content_read()?;
        assert_eq!(*doc_id, self.doc.id);
        Ok(self.links.clone())
    }
}

#[test]
fn index_and_inspect_read_the_authorized_project_through_minimal_ports() {
    let view = FeatureView::new();
    let index = run_read(&view, view.access.caller.id.as_str(), "P-1", |v, pid| {
        tree_ops::read_index(v, pid)
    })
    .unwrap();
    assert_eq!(index.project_id, view.doc.project_id.as_str());
    assert_eq!(index.documents[0].id, view.doc.id.as_str());
    let params = DocsInspectParams {
        project: "P-1".into(),
        document: view.doc.path.as_str().into(),
    };
    let inspected = run_read(
        &view,
        view.access.caller.id.as_str(),
        &params.project,
        |v, pid| tree_ops::read_inspect(v, pid, &params),
    )
    .unwrap();
    assert_eq!(inspected.body_markdown, view.doc.body_markdown);
}

#[test]
fn create_validates_the_owner_and_emits_document_and_index_as_one_durable_change() {
    let view = FeatureView::new();
    let params = view.create_params();
    let change = run_write(
        &view,
        NOW,
        view.access.caller.id.as_str(),
        &params.project,
        |v, caller| tree_ops::decide_create(v, caller, &params, id(6).to_string()),
    )
    .unwrap();
    assert_eq!(change.ack, Ack::Durable);
    let paths: Vec<_> = change.files.iter().map(|f| f.path().to_string()).collect();
    assert_eq!(
        paths,
        [
            format!("state/projects/{}/docs/guides/next.md", id(3)),
            format!("state/projects/{}/docs/index.yaml", id(3)),
        ]
    );
    let reply: DocsWriteResult = serde_json::from_slice(&change.reply).unwrap();
    assert_eq!(reply.document.id, id(6).as_str());
    assert_eq!(
        reply.document.owner_employee_id,
        Some(view.access.caller.id.to_string())
    );
    assert_eq!(
        *view.access.calls.borrow(),
        ["employee", "project", "team_chain", "employee"]
    );

    let params = DocsCreateParams {
        owner_employee_id: Some(id(9).to_string()),
        ..params
    };
    let error = run_write(
        &view,
        NOW,
        view.access.caller.id.as_str(),
        &params.project,
        |v, caller| tree_ops::decide_create(v, caller, &params, id(6).to_string()),
    )
    .unwrap_err();
    assert!(matches!(error, Denied::Refused(api) if api.code == ErrorCode::InvalidRequest));
}

#[test]
fn hidden_project_reads_and_archived_writes_never_touch_document_content() {
    let mut view = FeatureView::new();
    view.access.project.as_mut().unwrap().owner_team_id = id(9);
    let error = run_read(&view, view.access.caller.id.as_str(), "P-1", |v, pid| {
        tree_ops::read_index(v, pid)
    })
    .unwrap_err();
    assert!(matches!(error, Denied::Refused(api) if api.code == ErrorCode::NotFound));
    assert_eq!(view.content_reads.get(), 0);

    view.access.project.as_mut().unwrap().owner_team_id = id(1);
    view.access.project.as_mut().unwrap().archived = true;
    let params = view.create_params();
    let error = run_write(
        &view,
        NOW,
        view.access.caller.id.as_str(),
        &params.project,
        |v, caller| tree_ops::decide_create(v, caller, &params, id(6).to_string()),
    )
    .unwrap_err();
    assert!(matches!(error, Denied::Refused(api) if api.code == ErrorCode::NotAuthorized));
    assert_eq!(view.content_reads.get(), 0);
}

#[test]
fn linked_document_delete_remains_a_conflict_with_the_narrow_content_port() {
    let mut view = FeatureView::new();
    view.links = vec![id(8).to_string()];
    let params = DocsDeleteParams {
        project: "P-1".into(),
        document_id: view.doc.id.to_string(),
        expected_revision: 1,
        ..Default::default()
    };
    let error = run_write(
        &view,
        NOW,
        view.access.caller.id.as_str(),
        &params.project,
        |v, caller| tree_ops::decide_delete(v, caller, &params),
    )
    .unwrap_err();
    assert!(matches!(error, Denied::Refused(api) if api.code == ErrorCode::Conflict));
}

#[test]
fn content_storage_errors_abort_reads_and_writes() {
    let mut view = FeatureView::new();
    view.fail_content = true;
    let read = run_read(&view, view.access.caller.id.as_str(), "P-1", |v, pid| {
        tree_ops::read_index(v, pid)
    })
    .unwrap_err();
    let params = view.create_params();
    let write = run_write(
        &view,
        NOW,
        view.access.caller.id.as_str(),
        &params.project,
        |v, caller| tree_ops::decide_create(v, caller, &params, id(6).to_string()),
    )
    .unwrap_err();
    for error in [read, write] {
        assert!(matches!(error, Denied::Storage(_)));
        assert!(matches!(
            error.into_refusal(),
            Refusal::Invalid(StoreError::Engine(_))
        ));
    }
}

#[test]
fn media_decision_uses_the_same_narrow_ports_and_rechecks_write_access() {
    let mut view = FeatureView::new();
    let params = DocsPutMediaParams {
        project: "P-1".into(),
        file_name: "diagram.png".into(),
        media_type: "image/png".into(),
        title: "Diagram".into(),
        content_base64: base64::engine::general_purpose::STANDARD
            .encode(crate::attachments::testkit::sample_png(1, 1)),
        ..Default::default()
    };
    let prepared = put_media::prepare(&params).unwrap();
    let change = put_media::decide(
        &view,
        NOW,
        view.access.caller.id.as_str(),
        &params,
        &prepared,
        id(7),
    )
    .unwrap();
    let reply: DocsPutMediaResult = serde_json::from_slice(&change.reply).unwrap();
    assert_eq!(reply.media.path, "media/diagram.png");
    assert_eq!(change.ack, Ack::Durable);
    assert_eq!(change.files.len(), 3);

    view.access.project.as_mut().unwrap().archived = true;
    let reads_before = view.content_reads.get();
    let error = put_media::decide(
        &view,
        NOW,
        view.access.caller.id.as_str(),
        &params,
        &prepared,
        id(7),
    )
    .unwrap_err();
    assert!(matches!(error, Denied::Refused(api) if api.code == ErrorCode::NotAuthorized));
    assert_eq!(view.content_reads.get(), reads_before);
}
