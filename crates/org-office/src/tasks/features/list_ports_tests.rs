//! The complete list use case needs only its query capabilities, on fakes and engine views.

use std::cell::RefCell;
use std::collections::BTreeMap;

use org_proto::tasks::{
    BlockingDependencyWire, ChecklistSection, TaskPriority, TaskSortMode, TaskStatus,
    TasksListParams,
};
use org_proto::ErrorCode;
use org_store::{
    testkit::MemoryEngine, Cursor, Engine, EngineError, FeedPosition, HighWaters, Id, Sha256,
};

use super::{list_tasks, require_task};
use crate::tasks::features::decode_refusal;
use crate::tasks::ports::{TaskListRead, TaskLookup, TasksWrite};
use crate::tasks::query::{TaskListPage, TaskListQuery, TaskRollup};
use crate::tasks::records::{TaskLinkRecord, TaskMeta, TaskRecord};

#[derive(Debug, PartialEq, Eq)]
enum Read {
    Lookup(String),
    Page(Box<TaskListQuery>),
    Rollups(Vec<Id>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailingRead {
    Lookup,
    Page,
    Rollups,
}

/// Deliberately has no messaging, process, attachment or broad tasks implementation.
#[derive(Default)]
struct QueryView {
    references: BTreeMap<String, TaskRecord>,
    page: TaskListPage,
    rollups: BTreeMap<Id, TaskRollup>,
    reads: RefCell<Vec<Read>>,
    failing: Option<FailingRead>,
}

impl TaskLookup for QueryView {
    fn resolve_task(&self, reference: &str) -> Result<Option<TaskRecord>, EngineError> {
        self.reads.borrow_mut().push(Read::Lookup(reference.into()));
        if self.failing == Some(FailingRead::Lookup) {
            return Err(EngineError::new("lookup failed"));
        }
        Ok(self.references.get(reference).cloned())
    }
}

impl TaskListRead for QueryView {
    fn task_page(&self, query: &TaskListQuery) -> Result<TaskListPage, EngineError> {
        self.reads
            .borrow_mut()
            .push(Read::Page(Box::new(query.clone())));
        if self.failing == Some(FailingRead::Page) {
            return Err(EngineError::new("page failed"));
        }
        Ok(self.page.clone())
    }

    fn task_rollups(&self, ids: &[Id]) -> Result<BTreeMap<Id, TaskRollup>, EngineError> {
        self.reads.borrow_mut().push(Read::Rollups(ids.to_vec()));
        if self.failing == Some(FailingRead::Rollups) {
            return Err(EngineError::new("rollups failed"));
        }
        Ok(self.rollups.clone())
    }
}

fn id(n: u64) -> Id {
    Id::parse(&format!("01900000-0000-7000-8000-{n:012x}")).expect("test UUIDv7")
}

fn task(n: u64) -> TaskRecord {
    TaskRecord {
        id: id(n),
        office_code: "A".into(),
        number: n,
        team_id: id(100),
        assigned_team_id: None,
        project_id: None,
        task_type: "task".into(),
        work_type: None,
        title: format!("Task {n}"),
        status: TaskStatus::Todo,
        assignee_id: None,
        body_markdown: String::new(),
        feature_id: None,
        milestone_id: None,
        priority: TaskPriority::Normal,
        effort: None,
        severity: None,
        resolution: None,
        blocked_reason: None,
        blocked_since: None,
        waiting_on_owner: false,
        rank_order: None,
        labels: Vec::new(),
        reference_files: Vec::new(),
        modified_files: Vec::new(),
        repositories: Vec::new(),
        details: None,
        final_summary: None,
        meta: TaskMeta::created(&id(101), "2026-11-20T00:00:00Z"),
    }
}

#[test]
fn narrow_list_reads_one_page_and_its_rollups_preserving_order_and_total() {
    let mut rollup = TaskRollup {
        comment_count: 3,
        watcher_count: 2,
        depends_on: vec![id(9), id(9)],
        dependents: vec![id(10)],
        unmet_blocking_dependencies: vec![BlockingDependencyWire {
            id: id(9).to_string(),
            key: "T-A9".into(),
            title: "Task 9".into(),
            status: TaskStatus::Todo,
            cancelled: false,
        }],
        ..TaskRollup::default()
    };
    rollup.add_steps(ChecklistSection::Acceptance, 4, 2);
    let view = QueryView {
        references: BTreeMap::from([(" T-A9 ".into(), task(9)), (id(10).to_string(), task(10))]),
        page: TaskListPage {
            tasks: vec![task(2), task(1)],
            total: 17,
        },
        // The other row has no rollup and must retain the default counts.
        rollups: BTreeMap::from([(id(2), rollup)]),
        ..QueryView::default()
    };
    let params = TasksListParams {
        depends_on: Some(" T-A9 ".into()),
        dependent_of: Some(id(10).to_string()),
        sort: TaskSortMode::UpdatedDesc,
        offset: Some(5),
        limit: Some(2),
        ..TasksListParams::default()
    };
    let narrow: &dyn TaskListRead = &view;
    let result = list_tasks(narrow, &params).expect("minimal read capabilities suffice");

    assert_eq!(result.total, 17);
    assert_eq!(
        result
            .tasks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        [id(2).as_str(), id(1).as_str()]
    );
    let row = &result.tasks[0];
    assert_eq!((row.key.as_str(), row.title.as_str()), ("T-A2", "Task 2"));
    assert_eq!((row.checklist_total, row.checklist_done), (4, 2));
    assert_eq!((row.ac_total, row.ac_done), (4, 2));
    assert_eq!((row.comment_count, row.watcher_count), (3, 2));
    assert_eq!(row.depends_on, [id(9).to_string()]);
    assert_eq!(row.dependents, [id(10).to_string()]);
    assert!(row.dependency_blocked);
    assert_eq!(row.unmet_blocking_dependencies[0].key, "T-A9");
    let defaulted = &result.tasks[1];
    assert_eq!((defaulted.checklist_total, defaulted.comment_count), (0, 0));
    assert!(defaulted.depends_on.is_empty());
    assert!(!defaulted.dependency_blocked);
    assert_eq!(
        *view.reads.borrow(),
        [
            Read::Lookup(" T-A9 ".into()),
            Read::Lookup(id(10).to_string()),
            Read::Page(Box::new(TaskListQuery {
                depends_on: Some(id(9)),
                dependent_of: Some(id(10)),
                sort: TaskSortMode::UpdatedDesc,
                offset: 5,
                limit: Some(2),
                ..TaskListQuery::default()
            })),
            Read::Rollups(vec![id(2), id(1)]),
        ]
    );
}

#[test]
fn an_empty_page_keeps_the_matching_total_and_reads_no_other_rollups() {
    let view = QueryView {
        page: TaskListPage {
            total: 17,
            ..TaskListPage::default()
        },
        ..QueryView::default()
    };
    let result = list_tasks(
        &view,
        &TasksListParams {
            offset: Some(20),
            ..TasksListParams::default()
        },
    )
    .expect("empty page");
    assert_eq!(result.total, 17);
    assert!(result.tasks.is_empty());
    assert_eq!(
        *view.reads.borrow(),
        [
            Read::Page(Box::new(TaskListQuery {
                offset: 20,
                ..TaskListQuery::default()
            })),
            Read::Rollups(Vec::new()),
        ]
    );
}

#[test]
fn invalid_filters_and_unknown_references_stop_before_page_reads() {
    let view = QueryView::default();
    let invalid = list_tasks(
        &view,
        &TasksListParams {
            ready: true,
            dependency_blocked: true,
            ..TasksListParams::default()
        },
    )
    .expect_err("contradictory filters");
    assert_eq!(decode_refusal(&invalid).code, ErrorCode::InvalidRequest);
    assert!(view.reads.borrow().is_empty());

    for dependent_of in [false, true] {
        view.reads.borrow_mut().clear();
        let mut params = TasksListParams::default();
        if dependent_of {
            params.dependent_of = Some("T-ZZ9".into());
        } else {
            params.depends_on = Some("T-ZZ9".into());
        }
        let missing = list_tasks(&view, &params).expect_err("unknown dependency");
        let error = decode_refusal(&missing);
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(error.message, "task `T-ZZ9` not found");
        assert_eq!(*view.reads.borrow(), [Read::Lookup("T-ZZ9".into())]);
    }
}

#[test]
fn each_narrow_read_failure_retains_storage_refusal_and_stops_the_list() {
    for (failing, message, reads) in [
        (FailingRead::Lookup, "lookup failed", 1),
        (FailingRead::Page, "page failed", 2),
        (FailingRead::Rollups, "rollups failed", 3),
    ] {
        let view = QueryView {
            references: BTreeMap::from([("T-A9".into(), task(9))]),
            failing: Some(failing),
            ..QueryView::default()
        };
        let refusal = list_tasks(
            &view,
            &TasksListParams {
                depends_on: Some("T-A9".into()),
                ..TasksListParams::default()
            },
        )
        .expect_err("failed read");
        let error = decode_refusal(&refusal);
        assert_eq!(error.code, ErrorCode::StorageError, "{failing:?}");
        assert_eq!(
            error.message,
            format!("task storage error: projection engine: {message}")
        );
        assert_eq!(view.reads.borrow().len(), reads, "{failing:?}");
    }
}

#[test]
fn memory_views_forward_reference_resolution_paging_and_dependency_rollups() {
    let engine = MemoryEngine::new();
    let mut tx = engine.begin().expect("transaction");
    for n in 1..=3 {
        tx.put_task(&task(n)).expect("seed task");
        if n > 1 {
            tx.put_task_links(
                &id(n),
                &[TaskLinkRecord {
                    source_id: id(n),
                    id: id(200 + n),
                    kind: "depends_on".into(),
                    target_kind: "task".into(),
                    target_id: id(1),
                }],
            )
            .expect("seed dependency");
        }
    }
    assert_eq!(
        require_task(&tx, " T-A1 ").expect("transaction lookup"),
        task(1)
    );
    engine
        .commit(
            tx,
            &Cursor {
                ordinal: 1,
                sha256: Sha256::of(b"task query ports"),
                feed: FeedPosition::default(),
                high_waters: HighWaters::default(),
            },
        )
        .expect("commit seed");
    let snapshot = engine.snapshot().expect("snapshot");
    let narrow: &dyn TaskListRead = &snapshot;
    for reference in [" T-A1 ".to_owned(), id(1).to_string()] {
        assert_eq!(
            require_task(narrow, &reference).expect("snapshot lookup"),
            task(1)
        );
    }
    for reference in ["", "not-a-task", "T-ZZ9"] {
        let refusal = require_task(narrow, reference).expect_err("unknown reference");
        assert_eq!(decode_refusal(&refusal).code, ErrorCode::NotFound);
    }
    let result = list_tasks(
        narrow,
        &TasksListParams {
            depends_on: Some("T-A1".into()),
            sort: TaskSortMode::Number,
            offset: Some(1),
            limit: Some(1),
            ..TasksListParams::default()
        },
    )
    .expect("engine-backed list through narrow port");
    assert_eq!(result.total, 2);
    assert_eq!(result.tasks.len(), 1);
    assert_eq!(result.tasks[0].key, "T-A3");
    assert_eq!(result.tasks[0].depends_on, [id(1).to_string()]);
    assert!(result.tasks[0].dependency_blocked);
}
