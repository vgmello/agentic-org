//! Consumer-owned ports of the documentation tree family. Content queries do not require
//! organization or process storage; access policy asks only for its employee, team and
//! project lookups. Both capabilities must describe the same consistent view.

use org_store::{Engine, EngineError, Id};

use super::records::{DocEntry, DocMedia, ProjectDoc};
use crate::organization::records::Employee;
use crate::projects::ports::ProjectsRead;
use crate::projects::records::Project;

/// The directory facts needed to authorize a documentation operation and validate its owner.
/// This is a read capability, not an authorization decision: every operation still goes
/// through [`super::access::authorize`].
pub trait ProjectDocsAccessRead {
    fn docs_employee(&self, id: &Id) -> Result<Option<Employee>, EngineError>;
    /// Home team and its ancestors, or `None` when the chain is missing or broken.
    fn docs_team_chain(&self, id: &Id) -> Result<Option<Vec<Id>>, EngineError>;
    /// Resolves the existing project ID, `P-<number>` and slug reference forms.
    fn resolve_docs_project(&self, reference: &str) -> Result<Option<Project>, EngineError>;
}

/// Existing Memory, SQLite and erased office views reuse the directory's single lookup
/// implementation. Feature-only views need implement just [`ProjectDocsAccessRead`].
impl<T: ProjectsRead + ?Sized> ProjectDocsAccessRead for T {
    fn docs_employee(&self, id: &Id) -> Result<Option<Employee>, EngineError> {
        self.employee(id)
    }

    fn docs_team_chain(&self, id: &Id) -> Result<Option<Vec<Id>>, EngineError> {
        self.team_chain(id)
    }

    fn resolve_docs_project(&self, reference: &str) -> Result<Option<Project>, EngineError> {
        self.resolve_project(reference)
    }
}

/// Queries over projected documents and media.
pub trait ProjectDocsRead {
    /// Every document of `project` without its body, in path order.
    fn project_doc_entries(&self, project: &Id) -> Result<Vec<DocEntry>, EngineError>;
    /// The document with this ID and its body, in whichever project it is.
    fn project_doc(&self, id: &Id) -> Result<Option<ProjectDoc>, EngineError>;
    /// Every media asset of `project`, in path order.
    fn project_doc_media(&self, project: &Id) -> Result<Vec<DocMedia>, EngineError>;
    /// Every project with at least one document or media asset, in ID order.
    fn projects_with_docs(&self) -> Result<Vec<Id>, EngineError>;
    /// Sorted IDs of Why links referencing `(document, doc_id)` as source or target.
    fn document_link_ids(&self, doc_id: &Id) -> Result<Vec<String>, EngineError>;
}

/// Changes to projected documents and media inside a store transaction. Rows are keyed by
/// their file: removing a file removes the row at that path, never a row that moved away.
pub trait ProjectDocsWrite: ProjectDocsRead {
    fn put_project_doc(&mut self, doc: &ProjectDoc) -> Result<(), EngineError>;
    fn remove_project_doc_at(&mut self, project: &Id, path: &str) -> Result<(), EngineError>;
    fn put_doc_media(&mut self, media: &DocMedia) -> Result<(), EngineError>;
    fn remove_doc_media_at(&mut self, project: &Id, path: &str) -> Result<(), EngineError>;
}

/// An engine holding the documentation tree family.
pub trait ProjectDocsEngine: Engine<Tx: ProjectDocsWrite, Snapshot: ProjectDocsRead> {}

impl<E> ProjectDocsEngine for E where E: Engine<Tx: ProjectDocsWrite, Snapshot: ProjectDocsRead> {}
