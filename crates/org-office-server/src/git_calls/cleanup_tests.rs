//! End-to-end tests for closed-task worktree cleanup (`TASK-333.85`, `doc-35`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use org_office::{Office, TestOffice};
use org_proto::git::{
    GitPushParams, RepoAttachParams, RepoRegisterParams, RepositoryKindWire, WorktreePrepareParams,
};
use org_proto::org::ProjectCreateParams;
use org_proto::tasks::{TaskStatus, TasksCreateParams, TasksTransitionParams};

use crate::live::LiveEvents;

use super::cleanup::{format_bytes, spawn_worktree_cleanup_loop};
use super::GitService;

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=Test Author",
            "-c",
            "user.email=author@example.test",
        ])
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} in {} failed: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn uuid(n: u64) -> String {
    format!("018bce85-1200-7000-8000-{n:012x}")
}

fn seed_origin_with_gitignore(dir: &Path) -> PathBuf {
    let bare = dir.join("origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    let seed = dir.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    run_git(&seed, &["init", "--initial-branch=main"]);
    std::fs::write(seed.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    std::fs::write(seed.join("README.md"), "# Seed\n").unwrap();
    run_git(&seed, &["add", "."]);
    run_git(&seed, &["commit", "-m", "initial"]);
    run_git(&seed, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run_git(&seed, &["push", "origin", "main"]);
    bare
}

struct CleanupFixture {
    office: Arc<Office>,
    owner: String,
    team_id: String,
    project_id: String,
    repo_id: String,
    bare_origin: PathBuf,
    svc: Arc<GitService>,
    _origin_tmp: tempfile::TempDir,
}

impl CleanupFixture {
    fn new() -> Self {
        let office = Arc::new(Office::for_test(TestOffice::sqlite(
            org_office_sqlite::sqlite_backend(),
        )));
        let owner = office.owner_member_id().to_owned();
        let team_id = office.org_snapshot().unwrap().teams[0].id.clone();
        let live = Arc::new(LiveEvents::for_owner(Box::new(|| {}), owner.clone()));
        let svc = Arc::new(GitService::new(Arc::clone(&office), live));

        let origin_tmp = tempfile::tempdir().unwrap();
        let bare_origin = seed_origin_with_gitignore(origin_tmp.path());

        let proj_params: ProjectCreateParams = serde_json::from_value(serde_json::json!({
            "command_id": uuid(1),
            "name": "Core",
            "slug": "core",
            "owner_team_id": team_id,
            "contributing_team_ids": [],
        }))
        .unwrap();
        let project_id = office
            .submit_org(
                &owner,
                org_office::rules::OrgCommand::ProjectCreate(proj_params),
            )
            .unwrap()
            .unwrap()
            .id
            .unwrap();
        let repo_id = uuid(2);
        svc.handle_register(
            &owner,
            RepoRegisterParams {
                command_id: uuid(3),
                repository_id: repo_id.clone(),
                key: Some("core".into()),
                kind: RepositoryKindWire::Local,
                remote_url: None,
                origin_path: Some(bare_origin.to_str().unwrap().to_owned()),
            },
        )
        .unwrap();
        svc.handle_attach(
            &owner,
            RepoAttachParams {
                command_id: uuid(4),
                project: project_id.clone(),
                repository: "core".into(),
                integration_branch: "main".into(),
            },
        )
        .unwrap();

        Self {
            office,
            owner,
            team_id,
            project_id,
            repo_id,
            bare_origin,
            svc,
            _origin_tmp: origin_tmp,
        }
    }

    fn create_and_prepare_task(&self, seq: u64, title: &str) -> (String, PathBuf, String) {
        let task_id = uuid(50 + seq);
        let created = self
            .office
            .task_create(
                &self.owner,
                TasksCreateParams {
                    command_id: uuid(100 + seq),
                    task_id: task_id.clone(),
                    title: title.into(),
                    team_id: Some(self.team_id.clone()),
                    project_id: Some(self.project_id.clone()),
                    assignee_id: Some(self.owner.clone()),
                    task_type: Some("task".into()),
                    work_type: None,
                    body_markdown: String::new(),
                    priority: None,
                    effort: None,
                    severity: None,
                    rank_order: None,
                    labels: vec![],
                    assigned_team_id: None,
                    reference_files: vec![],
                    modified_files: vec![],
                    depends_on: vec![],
                    details: None,
                    dod: Some(vec![]),
                    attachment_ids: vec![],
                },
            )
            .unwrap()
            .unwrap();
        let prep = self
            .svc
            .handle_worktree_prepare(
                &self.owner,
                WorktreePrepareParams {
                    command_id: uuid(200 + seq),
                    task: created.task.key.clone(),
                    repository: "core".into(),
                    base_branch: None,
                },
            )
            .unwrap();
        (
            created.task.id,
            PathBuf::from(prep.worktree.worktree_path),
            prep.worktree.branch,
        )
    }

    fn transition_task(&self, seq: u64, task_id: &str, to: TaskStatus) {
        let current = self.office.task_inspect(task_id).unwrap().unwrap();
        self.office
            .task_transition(
                &self.owner,
                TasksTransitionParams {
                    command_id: uuid(300 + seq),
                    task: task_id.to_owned(),
                    expected_revision: current.task.revision,
                    status: to,
                    reason: Some("test transition".into()),
                    blocked_reason: None,
                    waiting_on_owner: None,
                    resolution: None,
                    note: None,
                    done_anyway_reason: None,
                    final_summary: Some("completed in test".into()),
                },
            )
            .unwrap()
            .unwrap();
    }
}

#[test]
fn task333_85_sweep_cleans_done_and_cancelled_tasks_reclaims_build_dirs_and_protects_dirty_unpushed(
) {
    let fx = CleanupFixture::new();

    // 1. Open task stays untouched even if clean.
    let (_open_id, open_wt, _open_branch) = fx.create_and_prepare_task(1, "Still open");

    // 2. Done task with pushed commit + large ignored target/ & node_modules/: cleaned + freed_bytes.
    let (done_id, done_wt, done_branch) = fx.create_and_prepare_task(2, "Pushed and done");
    std::fs::write(done_wt.join("feature.txt"), "shipped\n").unwrap();
    run_git(&done_wt, &["add", "feature.txt"]);
    run_git(&done_wt, &["commit", "-m", "add feature"]);
    fx.svc
        .handle_git_push(
            &fx.owner,
            GitPushParams {
                task: done_id.clone(),
                repository: Some(fx.repo_id.clone()),
            },
        )
        .unwrap();
    std::fs::create_dir_all(done_wt.join("target/debug")).unwrap();
    std::fs::write(done_wt.join("target/debug/blob.rlib"), vec![7u8; 96 * 1024]).unwrap();
    std::fs::create_dir_all(done_wt.join("node_modules/pkg")).unwrap();
    std::fs::write(
        done_wt.join("node_modules/pkg/index.js"),
        vec![9u8; 48 * 1024],
    )
    .unwrap();
    fx.transition_task(2, &done_id, TaskStatus::Done);

    // 3. Done task with uncommitted edits: MUST NOT be deleted.
    let (dirty_id, dirty_wt, _dirty_branch) = fx.create_and_prepare_task(3, "Dirty done");
    std::fs::write(dirty_wt.join("uncommitted.txt"), "keep me\n").unwrap();
    fx.transition_task(3, &dirty_id, TaskStatus::Done);

    // 4. Done task with unpushed local commit: MUST NOT be deleted.
    let (unpushed_id, unpushed_wt, _unpushed_branch) =
        fx.create_and_prepare_task(4, "Unpushed done");
    std::fs::write(unpushed_wt.join("local.txt"), "unpushed\n").unwrap();
    run_git(&unpushed_wt, &["add", "local.txt"]);
    run_git(&unpushed_wt, &["commit", "-m", "local only"]);
    fx.transition_task(4, &unpushed_id, TaskStatus::Done);

    // 5. Cancelled task with zero commits (never pushed): removed cleanly without remote merged/ tag.
    let (cancelled_id, cancelled_wt, cancelled_branch) =
        fx.create_and_prepare_task(5, "Cancelled empty");
    std::fs::create_dir_all(cancelled_wt.join("target")).unwrap();
    std::fs::write(cancelled_wt.join("target/tmp.o"), vec![3u8; 32 * 1024]).unwrap();
    fx.transition_task(5, &cancelled_id, TaskStatus::Cancelled);

    let report = fx.svc.sweep_closed_task_worktrees();
    assert_eq!(report.cleaned, 2);
    assert_eq!(report.skipped_open, 1);
    assert_eq!(report.skipped_dirty, 1);
    assert_eq!(report.skipped_unpushed, 1);
    assert_eq!(report.skipped_error, 0);
    assert!(
        report.freed_bytes >= (96 + 48 + 32) * 1024,
        "freed_bytes must include reclaimed target/ and node_modules/: {}",
        report.freed_bytes
    );

    assert!(open_wt.exists(), "open task worktree must stay");
    assert!(
        !done_wt.exists(),
        "pushed done task worktree must be removed"
    );
    assert!(
        !cancelled_wt.exists(),
        "empty cancelled task worktree must be removed"
    );
    assert!(
        dirty_wt.join("uncommitted.txt").exists(),
        "dirty closed worktree must never be deleted"
    );
    assert!(
        unpushed_wt.join("local.txt").exists(),
        "unpushed closed worktree must never be deleted"
    );

    // Remote tags: pushed closed branch got archive/ tag; empty cancelled branch created no spurious tag.
    let tags = run_git(&fx.bare_origin, &["tag", "--list"]);
    assert!(
        tags.lines().any(|t| t == format!("archive/{done_branch}")),
        "expected archive tag for closed pushed branch, got: {tags}"
    );
    assert!(
        !tags.contains(&cancelled_branch),
        "empty cancelled branch must not create a remote tag: {tags}"
    );

    // Second sweep is idempotent (cleaned workspaces are no longer active).
    let second = fx.svc.sweep_closed_task_worktrees();
    assert_eq!(second.cleaned, 0);
    assert_eq!(second.skipped_open, 1);
    assert_eq!(second.skipped_dirty, 1);
    assert_eq!(second.skipped_unpushed, 1);
}

#[test]
fn task333_85_background_sweeper_cleans_on_wake_and_stops_cleanly() {
    let fx = CleanupFixture::new();
    let (task_id, wt_path, _branch) = fx.create_and_prepare_task(10, "Background wake cleanup");
    assert!(wt_path.exists());

    let stop = Arc::new(AtomicBool::new(false));
    let handle = spawn_worktree_cleanup_loop(
        Arc::clone(&fx.svc),
        Arc::clone(&stop),
        Duration::from_secs(3600),
    )
    .expect("spawn cleanup thread");

    fx.transition_task(10, &task_id, TaskStatus::Cancelled);
    fx.svc.notify_cleanup_needed();

    let deadline = Instant::now() + Duration::from_secs(5);
    while wt_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        !wt_path.exists(),
        "woken background cleanup loop must remove closed task worktree promptly"
    );

    stop.store(true, Ordering::SeqCst);
    fx.svc.notify_cleanup_needed();
    handle.join().expect("cleanup thread joins promptly");
}

#[test]
fn format_bytes_scales_cleanly() {
    assert_eq!(format_bytes(512), "512 bytes");
    assert_eq!(format_bytes(2048), "2.0 KiB (2048 bytes)");
    assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MiB (3145728 bytes)");
    assert_eq!(
        format_bytes(2 * 1024 * 1024 * 1024),
        "2.0 GiB (2147483648 bytes)"
    );
}
