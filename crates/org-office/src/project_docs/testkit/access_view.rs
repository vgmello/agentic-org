//! A documentation-policy fixture with no engine, organization, process or content port.

use std::cell::RefCell;

use org_store::{EngineError, Id, Timestamp};

use crate::organization::records::{By, Employee, EmployeeKind, EmployeeStatus, Meta};
use crate::project_docs::ports::ProjectDocsAccessRead;
use crate::projects::records::Project;

pub fn id(number: u64) -> Id {
    Id::parse(&format!("01900000-0000-7000-8000-{number:012x}")).unwrap()
}

pub const NOW: Timestamp = Timestamp(1_720_000_000_000);

pub struct AccessView {
    pub caller: Employee,
    pub employee_present: bool,
    pub project: Option<Project>,
    pub chain: Option<Vec<Id>>,
    pub fail_on: Option<&'static str>,
    pub calls: RefCell<Vec<&'static str>>,
    pub references: RefCell<Vec<String>>,
}

impl AccessView {
    pub fn new() -> Self {
        let meta = Meta::created(&By::System, NOW);
        Self {
            caller: Employee {
                id: id(4),
                handle: "docs-agent".into(),
                kind: EmployeeKind::Agent,
                name: "Docs Agent".into(),
                home_team_id: id(2),
                role_id: None,
                reports_to_employee_id: None,
                status: EmployeeStatus::Active,
                contact: None,
                title: None,
                focus: None,
                role_text: None,
                title_in_team: None,
                offboarded_at: None,
                may_hire: false,
                builtin_key: None,
                meta: meta.clone(),
                body: String::new(),
            },
            employee_present: true,
            project: Some(Project {
                id: id(3),
                number: 1,
                slug: "docs-project".into(),
                name: "Docs Project".into(),
                owner_team_id: id(1),
                archived: false,
                development_process_id: None,
                contributing_team_ids: Vec::new(),
                repositories: Vec::new(),
                default_dod: None,
                meta,
            }),
            chain: Some(vec![id(1), id(2)]),
            fail_on: None,
            calls: RefCell::new(Vec::new()),
            references: RefCell::new(Vec::new()),
        }
    }

    fn record(&self, operation: &'static str) -> Result<(), EngineError> {
        self.calls.borrow_mut().push(operation);
        if self.fail_on == Some(operation) {
            Err(EngineError::new(format!("{operation} storage failure")))
        } else {
            Ok(())
        }
    }
}

impl ProjectDocsAccessRead for AccessView {
    fn docs_employee(&self, id: &Id) -> Result<Option<Employee>, EngineError> {
        self.record("employee")?;
        Ok((self.employee_present && *id == self.caller.id).then(|| self.caller.clone()))
    }

    fn docs_team_chain(&self, id: &Id) -> Result<Option<Vec<Id>>, EngineError> {
        self.record("team_chain")?;
        assert_eq!(*id, self.caller.home_team_id);
        Ok(self.chain.clone())
    }

    fn resolve_docs_project(&self, reference: &str) -> Result<Option<Project>, EngineError> {
        self.record("project")?;
        self.references.borrow_mut().push(reference.to_owned());
        Ok(self.project.clone())
    }
}
