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
                    expected_revision: Some(current.task.revision),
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

#[test]
fn task333_85_prune_empty_parents_refuses_traversal_and_symlinks() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let teams_root = tmp.path().join("teams");
    let outside = tmp.path().join("outside");
    let outside_repos = outside.join("repositories");
    std::fs::create_dir_all(&teams_root).unwrap();
    std::fs::create_dir_all(&outside_repos).unwrap();

    // Traversal `..` attempting to escape `teams_root` must NEVER remove `outside/repositories`.
    let traversal_wt = teams_root.join("t1/../../outside/repositories/repo-1");
    super::cleanup::prune_empty_worktree_parents(&traversal_wt, &teams_root);
    assert!(
        outside_repos.exists(),
        "traversal path must never remove directories outside teams_root"
    );

    // Symlinked `repositories` directory inside `teams_root` must NEVER be removed.
    let task_dir = teams_root.join("t1/tasks/k1");
    std::fs::create_dir_all(&task_dir).unwrap();
    let sym_repos = task_dir.join("repositories");
    symlink(&outside_repos, &sym_repos).unwrap();
    super::cleanup::prune_empty_worktree_parents(&sym_repos.join("repo-1"), &teams_root);
    assert!(
        std::fs::symlink_metadata(&sym_repos).is_ok(),
        "symlink parent must never be removed"
    );
    assert!(outside_repos.exists());

    // Intermediate symlink (`task_dir` pointing outside `teams_root` to a directory containing an
    // empty `repositories/` subdir) must NEVER delete `outside/repositories`.
    let sym_task = teams_root.join("t1/tasks/k-sym");
    symlink(&outside, &sym_task).unwrap();
    super::cleanup::prune_empty_worktree_parents(
        &sym_task.join("repositories/repo-1"),
        &teams_root,
    );
    assert!(
        outside_repos.exists(),
        "intermediate symlink ancestor must never allow removing external repositories dir"
    );
    assert!(
        std::fs::symlink_metadata(&sym_task).is_ok(),
        "intermediate symlink ancestor itself must never be removed"
    );
}

#[test]
fn task333_85_merged_closed_task_gets_merged_tag_and_symlink_worktree_fails_closed() {
    use std::os::unix::fs::symlink;

    let fx = CleanupFixture::new();

    // 1. Merged closed task gets `merged/<branch>` tag via sweeper.
    let (merged_id, merged_wt, merged_branch) = fx.create_and_prepare_task(20, "Merged work");
    std::fs::write(merged_wt.join("merged.txt"), "landed\n").unwrap();
    run_git(&merged_wt, &["add", "merged.txt"]);
    run_git(&merged_wt, &["commit", "-m", "landed feature"]);
    let merged_sha = run_git(&merged_wt, &["rev-parse", "HEAD"]);
    fx.svc
        .handle_git_push(
            &fx.owner,
            GitPushParams {
                task: merged_id.clone(),
                repository: Some(fx.repo_id.clone()),
            },
        )
        .unwrap();
    // Simulate external PR merge into `main` on bare origin.
    run_git(
        &fx.bare_origin,
        &["update-ref", "refs/heads/main", &merged_sha],
    );
    fx.transition_task(20, &merged_id, TaskStatus::Done);

    // 2. Replaced worktree symlink fails closed (skipped_error, stays active, target untouched).
    let (sym_id, sym_wt, _sym_branch) = fx.create_and_prepare_task(21, "Symlink tamper");
    let decoy = tempfile::tempdir().unwrap();
    std::fs::remove_dir_all(&sym_wt).unwrap();
    symlink(decoy.path(), &sym_wt).unwrap();
    fx.transition_task(21, &sym_id, TaskStatus::Cancelled);

    let report = fx.svc.sweep_closed_task_worktrees();
    assert_eq!(report.cleaned, 1);
    assert_eq!(report.skipped_error, 1);
    assert!(!merged_wt.exists());
    assert!(
        decoy.path().exists(),
        "symlink target must remain untouched"
    );
    assert!(std::fs::symlink_metadata(&sym_wt).is_ok());

    let tags = run_git(&fx.bare_origin, &["tag", "--list"]);
    assert!(
        tags.lines().any(|t| t == format!("merged/{merged_branch}")),
        "merged closed task must receive merged/ tag, got: {tags}"
    );
}

#[test]
fn task333_85_active_session_preserves_closed_worktree_and_stop_aborts_sweep() {
    let fx = CleanupFixture::new();
    let (task_id, wt_path, _branch) = fx.create_and_prepare_task(30, "Active session task");
    fx.transition_task(30, &task_id, TaskStatus::Cancelled);

    // Attach a real SessionManager with an active binding for the workspace's employee.
    let sock_dir = tempfile::tempdir().unwrap();
    let cfg = org_office_sessions::SessionManagerConfig::with_runtimes(
        sock_dir.path().join("office.sock"),
        org_office_sessions::RuntimeRegistry::empty(),
    );
    let sessions = Arc::new(org_office_sessions::SessionManager::new(
        Arc::clone(&fx.office),
        cfg,
    ));
    let _binding = sessions
        .bindings()
        .issue(&fx.owner, "run-active", "sess-active", 42, None)
        .unwrap();

    // Clone GitService state onto an instance wired with `sessions`.
    let live = Arc::new(LiveEvents::for_owner(Box::new(|| {}), fx.owner.clone()));
    let svc_with_sessions =
        GitService::new(Arc::clone(&fx.office), live).with_sessions(Arc::downgrade(&sessions));

    // Active session must skip cleanup (`skipped_in_use == 1`).
    let in_use = svc_with_sessions.sweep_closed_task_worktrees();
    assert_eq!(in_use.skipped_in_use, 1);
    assert_eq!(in_use.cleaned, 0);
    assert!(wt_path.exists());

    // Stop flag set before sweep aborts immediately without touching worktrees.
    sessions.bindings().revoke(&fx.owner, None);
    let stop = AtomicBool::new(true);
    let stopped = svc_with_sessions.sweep_closed_task_worktrees_until(Some(&stop));
    assert_eq!(stopped.cleaned, 0);
    assert!(wt_path.exists());

    // Once session ends and stop is false, sweep removes the worktree cleanly.
    let done = svc_with_sessions.sweep_closed_task_worktrees();
    assert_eq!(done.cleaned, 1);
    assert!(!wt_path.exists());
}

#[test]
fn task333_85_mark_workspace_cleaned_cas_never_clobbers_replacement_branch() {
    let fx = CleanupFixture::new();
    let (task_id, _wt_path, branch) = fx.create_and_prepare_task(40, "CAS reopen guard");
    let ws_key = format!("{task_id}:{}:{}", fx.repo_id, fx.owner);

    // A stale cleanup carrying an older branch name must NOT mark the replacement active
    // workspace as cleaned.
    fx.svc
        .mark_workspace_cleaned(&ws_key, "task/T-A999-stale-branch");
    {
        let guard = fx.svc.state.lock().unwrap();
        let ws = guard.workspaces.get(&ws_key).expect("workspace exists");
        assert_eq!(ws.state, "active");
        assert_eq!(ws.branch, branch);
    }

    // Matching branch transitions state to "cleaned" cleanly.
    fx.svc.mark_workspace_cleaned(&ws_key, &branch);
    {
        let guard = fx.svc.state.lock().unwrap();
        let ws = guard.workspaces.get(&ws_key).expect("workspace exists");
        assert_eq!(ws.state, "cleaned");
    }
}
