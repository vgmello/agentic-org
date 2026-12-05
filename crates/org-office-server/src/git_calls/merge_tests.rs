//! End-to-end bare-repository tests for `review.merge` via [`GitService`] (`TASK-333.31`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use org_office::reviews::records::ResolvedCodePin;
use org_office::{Office, TestOffice};
use org_proto::git::{
    GitPushParams, RepoAttachParams, RepoRegisterParams, RepositoryKindWire, WorktreePrepareParams,
};
use org_proto::org::{MemberAddPersonParams, ProjectCreateParams, TeamCreateParams};
use org_proto::reviews::{
    ReviewMerge, ReviewMergeParams, ReviewMergeResult, ReviewRequestParams, ReviewResubmitParams,
    ReviewRoutingSpec, ReviewStatus, ReviewTargetKind, ReviewVerdict, ReviewVerdictParams,
    RoutingMode,
};
use org_proto::tasks::{TaskStatus, TasksChecklistCheckParams, TasksCreateParams};
use org_proto::{ErrorCode, Request};

use crate::live::LiveEvents;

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

fn try_git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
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
        .expect("spawn git")
}

fn seed_bare_origin(dir: &Path) -> (PathBuf, PathBuf) {
    let bare = dir.join("origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    let seed = dir.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    run_git(&seed, &["init", "--initial-branch=main"]);
    run_git(&seed, &["config", "user.name", "Seed"]);
    run_git(&seed, &["config", "user.email", "seed@example.test"]);
    std::fs::write(seed.join("README.md"), "# Seed\n").unwrap();
    run_git(&seed, &["add", "README.md"]);
    run_git(&seed, &["commit", "-m", "initial"]);
    run_git(&seed, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run_git(&seed, &["push", "origin", "main"]);
    (bare, seed)
}

#[test]
fn missing_task_ref_is_refused_even_when_the_approved_commit_is_the_base() {
    let dir = tempfile::tempdir().unwrap();
    let (origin, seed) = seed_bare_origin(dir.path());
    let base = run_git(&origin, &["rev-parse", "main"]);
    let missing = try_git(&origin, &["rev-parse", "--verify", "refs/heads/task"]);
    assert!(!missing.status.success());
    run_git(
        &seed,
        &["commit", "--allow-empty", "-m", "Unpublished change"],
    );
    let unpublished = run_git(&seed, &["rev-parse", "HEAD"]);
    for head in [base, unpublished] {
        let err = super::merge::require_reviewed_tip(None, &head).unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
        assert!(err.message.starts_with("head_moved"));
    }
}

fn uuid(n: u64) -> String {
    format!("018bce83-1200-7000-8000-{n:012x}")
}

fn dispatch_merge(
    svc: &GitService,
    member: &str,
    params: &ReviewMergeParams,
) -> Result<ReviewMergeResult, org_proto::ApiError> {
    let req = Request::new::<ReviewMerge>(1, params).unwrap();
    let resp = svc
        .dispatch(Some(member), &req)
        .expect("GitService must handle review.merge");
    match resp.outcome {
        org_proto::Outcome::Result(val) => Ok(serde_json::from_value(val).unwrap()),
        org_proto::Outcome::Error(err) => Err(err),
    }
}

#[test]
fn review_merge_bare_repo_e2e_checks_gates_merges_cleans_up_and_replays() {
    let office = Arc::new(Office::for_test(TestOffice::sqlite(
        org_office_sqlite::sqlite_backend(),
    )));
    let owner = office.owner_member_id().to_owned();
    let live = Arc::new(LiveEvents::for_owner(Box::new(|| {}), owner.clone()));
    let svc = GitService::new(Arc::clone(&office), live);

    let origin_tmp = tempfile::tempdir().unwrap();
    let (bare_origin, seed_clone) = seed_bare_origin(origin_tmp.path());

    let root_team = office.org_snapshot().unwrap().teams[0].id.clone();
    let platform_team = office
        .submit_org(
            &owner,
            org_office::rules::OrgCommand::TeamCreate(TeamCreateParams {
                command_id: uuid(10),
                name: "Platform".into(),
                slug: None,
                owner_team_id: Some(root_team.clone()),
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let leads_team = office
        .submit_org(
            &owner,
            org_office::rules::OrgCommand::TeamCreate(TeamCreateParams {
                command_id: uuid(11),
                name: "Leads".into(),
                slug: None,
                owner_team_id: Some(root_team.clone()),
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();

    let author = office
        .submit_org(
            &owner,
            org_office::rules::OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: uuid(12),
                name: "Dev Author".into(),
                handle: Some("dev-author".into()),
                home_team_id: Some(platform_team.clone()),
                contact: None,
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let reviewer = office
        .submit_org(
            &owner,
            org_office::rules::OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: uuid(13),
                name: "Dev Reviewer".into(),
                handle: Some("dev-reviewer".into()),
                home_team_id: Some(platform_team.clone()),
                contact: None,
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let lead_merger = office
        .submit_org(
            &owner,
            org_office::rules::OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: uuid(14),
                name: "Lead Merger".into(),
                handle: Some("lead-merger".into()),
                home_team_id: Some(leads_team.clone()),
                contact: None,
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();

    let proj_params: ProjectCreateParams = serde_json::from_value(serde_json::json!({
        "command_id": uuid(15),
        "name": "Core",
        "slug": "core",
        "owner_team_id": platform_team,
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

    let repo_id = uuid(20);
    svc.handle_register(
        &owner,
        RepoRegisterParams {
            command_id: uuid(21),
            repository_id: repo_id.clone(),
            key: Some("core-repo".into()),
            kind: RepositoryKindWire::Local,
            remote_url: None,
            origin_path: Some(bare_origin.to_str().unwrap().to_owned()),
        },
    )
    .unwrap();
    svc.handle_attach(
        &owner,
        RepoAttachParams {
            command_id: uuid(22),
            project: project_id.clone(),
            repository: "core-repo".into(),
            integration_branch: "main".into(),
        },
    )
    .unwrap();

    // Create task with one required DoD checklist step so we can verify dry-run prevents push.
    let task_id = uuid(30);
    let created_task = office
        .task_create(
            &owner,
            TasksCreateParams {
                command_id: uuid(31),
                task_id: task_id.clone(),
                team_id: Some(platform_team.clone()),
                assigned_team_id: None,
                project_id: Some(project_id.clone()),
                task_type: Some("task".into()),
                work_type: None,
                title: "Implement merge".into(),
                body_markdown: String::new(),
                assignee_id: Some(author.clone()),
                priority: None,
                effort: None,
                severity: None,
                rank_order: None,
                labels: vec![],
                reference_files: vec![],
                modified_files: vec![],
                depends_on: vec![],
                details: None,
                dod: Some(vec!["Tests pass".into()]),
                attachment_ids: vec![],
            },
        )
        .unwrap()
        .unwrap();

    let prepared = svc
        .handle_worktree_prepare(
            &author,
            WorktreePrepareParams {
                command_id: uuid(32),
                base_branch: None,
                task: created_task.task.key.clone(),
                repository: "core-repo".into(),
            },
        )
        .unwrap();
    let wt = PathBuf::from(&prepared.worktree.worktree_path);
    let base_oid = prepared.worktree.base_commit.clone();

    std::fs::write(wt.join("feature.txt"), "v1\n").unwrap();
    run_git(&wt, &["add", "feature.txt"]);
    run_git(&wt, &["commit", "-m", "add feature v1"]);
    let head1 = run_git(&wt, &["rev-parse", "HEAD"]);

    svc.handle_git_push(
        &author,
        GitPushParams {
            task: created_task.task.key.clone(),
            repository: Some("core-repo".into()),
        },
    )
    .unwrap();

    // Open code review and approve round 1 by non-author reviewer.
    let rev = office
        .review_request_with_pin(
            &author,
            ReviewRequestParams {
                command_id: uuid(40),
                review_id: uuid(41),
                target_kind: ReviewTargetKind::Code,
                title: "Review feature v1".into(),
                body_markdown: String::new(),
                kind_slug: "code-review".into(),
                category_slug: None,
                project_id: Some(project_id.clone()),
                task_id: Some(task_id.clone()),
                repository_id: Some(repo_id.clone()),
                branch: Some(prepared.worktree.branch.clone()),
                target_ref: None,
                base_oid: Some(base_oid.clone()),
                expected_head_oid: Some(head1.clone()),
                independent: true,
                routing: Some(ReviewRoutingSpec {
                    mode: RoutingMode::Explicit,
                    reviewer_ids: vec![reviewer.clone()],
                    team_id: None,
                }),
                session_mode: None,
                guidance_refs: vec![],
                criteria: vec![],
            },
            Some(ResolvedCodePin {
                base_oid: base_oid.clone(),
                head_oid: head1.clone(),
            }),
        )
        .unwrap()
        .unwrap();

    // Unapproved review -> Conflict("not_approved: ...").
    let err = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: uuid(42),
            review: rev.review.key.clone(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(err.message.starts_with("not_approved"), "{err:?}");

    office
        .review_verdict(
            &reviewer,
            ReviewVerdictParams {
                command_id: uuid(43),
                review: rev.review.key.clone(),
                round_number: 1,
                head_oid: Some(head1.clone()),
                verdict: ReviewVerdict::Approve,
                summary_markdown: "LGTM".into(),
                findings: vec![],
                attachment_ids: vec![],
            },
        )
        .unwrap()
        .unwrap();

    // Non-owner person outside Leads -> NotAuthorized("forbidden: ...").
    let err = dispatch_merge(
        &svc,
        &author,
        &ReviewMergeParams {
            command_id: uuid(44),
            review: rev.review.key.clone(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotAuthorized);
    assert!(err.message.starts_with("forbidden"), "{err:?}");

    // Unticked required DoD checklist step -> ChecklistIncomplete BEFORE pushing to bare origin!
    let main_before = run_git(&bare_origin, &["rev-parse", "refs/heads/main"]);
    let err = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: uuid(45),
            review: rev.review.key.clone(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::ChecklistIncomplete);
    assert_eq!(
        run_git(&bare_origin, &["rev-parse", "refs/heads/main"]),
        main_before,
        "origin main must not move when dry-run refuses ChecklistIncomplete"
    );

    // Tick the required checklist step.
    let inspected_task = office.task_inspect(&task_id).unwrap().unwrap();
    let step_id = inspected_task.checklist[0].id.clone();
    office
        .task_checklist_check(
            &author,
            TasksChecklistCheckParams {
                command_id: uuid(46),
                task: task_id.clone(),
                step_id,
                done: true,
                section: None,
                indices: vec![],
                expected_revision: Some(inspected_task.task.revision),
            },
        )
        .unwrap()
        .unwrap();

    let task_ref = format!("refs/heads/{}", prepared.worktree.branch);
    run_git(&bare_origin, &["update-ref", "-d", &task_ref, &head1]);
    let err = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: uuid(101),
            review: rev.review.key.clone(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(err.message.starts_with("head_moved"), "{err:?}");
    assert_eq!(run_git(&bare_origin, &["rev-parse", "main"]), main_before);

    // Advance task branch past approved head -> Conflict("head_moved: ...").
    std::fs::write(wt.join("feature.txt"), "v2\n").unwrap();
    run_git(&wt, &["add", "feature.txt"]);
    run_git(&wt, &["commit", "-m", "add feature v2"]);
    svc.handle_git_push(
        &author,
        GitPushParams {
            task: created_task.task.key.clone(),
            repository: Some("core-repo".into()),
        },
    )
    .unwrap();
    let err = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: uuid(47),
            review: rev.review.key.clone(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(err.message.starts_with("head_moved"), "{err:?}");

    // Advance origin main independently -> resubmit & approve -> Conflict("stale_base: ...").
    std::fs::write(seed_clone.join("OTHER.md"), "upstream change\n").unwrap();
    run_git(&seed_clone, &["add", "OTHER.md"]);
    run_git(&seed_clone, &["commit", "-m", "upstream commit"]);
    run_git(&seed_clone, &["push", "origin", "main"]);
    let upstream_tip = run_git(&bare_origin, &["rev-parse", "refs/heads/main"]);

    let head2 = run_git(&wt, &["rev-parse", "HEAD"]);
    let cur_rev = office
        .review_inspect(
            &owner,
            org_proto::reviews::ReviewInspectParams {
                review: rev.review.key.clone(),
                fields: None,
            },
        )
        .unwrap()
        .unwrap()
        .review
        .revision;
    let r2 = office
        .review_resubmit_with_pin(
            &author,
            ReviewResubmitParams {
                command_id: uuid(48),
                review: rev.review.key.clone(),
                expected_revision: cur_rev,
                expected_head_oid: Some(head2.clone()),
                session_mode: None,
                fresh: false,
                note_markdown: "v2".into(),
            },
            Some(ResolvedCodePin {
                base_oid: base_oid.clone(),
                head_oid: head2.clone(),
            }),
        )
        .unwrap()
        .unwrap();
    office
        .review_verdict(
            &reviewer,
            ReviewVerdictParams {
                command_id: uuid(49),
                review: rev.review.key.clone(),
                round_number: r2.round.round_number,
                head_oid: Some(head2.clone()),
                verdict: ReviewVerdict::Approve,
                summary_markdown: "LGTM v2".into(),
                findings: vec![],
                attachment_ids: vec![],
            },
        )
        .unwrap()
        .unwrap();
    let err = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: uuid(50),
            review: rev.review.key.clone(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(err.message.starts_with("stale_base"), "{err:?}");

    // Merge origin/main into the task branch, push, resubmit round 3, approve round 3.
    run_git(&wt, &["fetch", bare_origin.to_str().unwrap(), "main"]);
    run_git(&wt, &["merge", "--no-edit", "FETCH_HEAD"]);
    let head3 = run_git(&wt, &["rev-parse", "HEAD"]);
    svc.handle_git_push(
        &author,
        GitPushParams {
            task: created_task.task.key.clone(),
            repository: Some("core-repo".into()),
        },
    )
    .unwrap();
    let cur_rev = office
        .review_inspect(
            &owner,
            org_proto::reviews::ReviewInspectParams {
                review: rev.review.key.clone(),
                fields: None,
            },
        )
        .unwrap()
        .unwrap()
        .review
        .revision;
    let r3 = office
        .review_resubmit_with_pin(
            &author,
            ReviewResubmitParams {
                command_id: uuid(51),
                review: rev.review.key.clone(),
                expected_revision: cur_rev,
                expected_head_oid: Some(head3.clone()),
                session_mode: None,
                fresh: false,
                note_markdown: "rebased on main".into(),
            },
            Some(ResolvedCodePin {
                base_oid: upstream_tip.clone(),
                head_oid: head3.clone(),
            }),
        )
        .unwrap()
        .unwrap();
    office
        .review_verdict(
            &reviewer,
            ReviewVerdictParams {
                command_id: uuid(52),
                review: rev.review.key.clone(),
                round_number: r3.round.round_number,
                head_oid: Some(head3.clone()),
                verdict: ReviewVerdict::Approve,
                summary_markdown: "LGTM v3".into(),
                findings: vec![],
                attachment_ids: vec![],
            },
        )
        .unwrap()
        .unwrap();

    // Happy-path merge by Leads member!
    let merge_cmd = uuid(60);
    let merged = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: merge_cmd.clone(),
            review: rev.review.key.clone(),
        },
    )
    .unwrap();
    assert_eq!(merged.review.status, ReviewStatus::Closed);
    assert_eq!(merged.integration_branch, "main");
    assert_eq!(
        merged.review.closed_reason.as_deref(),
        Some(&*format!("merged {}", merged.merge_commit))
    );

    // Verify bare origin `main` points to the new merge commit with exact parents and tree.
    let origin_main = run_git(&bare_origin, &["rev-parse", "refs/heads/main"]);
    assert_eq!(origin_main, merged.merge_commit);
    let parents = run_git(&bare_origin, &["show", "-s", "--format=%P", &origin_main]);
    assert_eq!(parents, format!("{upstream_tip} {head3}"));
    let merge_tree = run_git(
        &bare_origin,
        &["rev-parse", &format!("{origin_main}^{{tree}}")],
    );
    let head_tree = run_git(&bare_origin, &["rev-parse", &format!("{head3}^{{tree}}")]);
    assert_eq!(merge_tree, head_tree);

    // Verify task is Done with final_summary naming the review and merge commit.
    let final_task = office.task_inspect(&task_id).unwrap().unwrap();
    assert_eq!(final_task.task.status, TaskStatus::Done);
    let summary = final_task.task.final_summary.unwrap().text;
    assert!(summary.contains(&rev.review.key), "{summary}");
    assert!(summary.contains(&merged.merge_commit), "{summary}");

    // Verify best-effort cleanup removed the worktree, pushed merged/<branch> tag, and deleted
    // the remote task branch.
    assert!(!wt.exists(), "merged worktree should be cleaned up");
    let tag_ref = format!("refs/tags/merged/{}", prepared.worktree.branch);
    assert_eq!(run_git(&bare_origin, &["rev-parse", &tag_ref]), head3);
    let remote_branch_check = try_git(
        &bare_origin,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/heads/{}", prepared.worktree.branch),
        ],
    );
    assert!(
        !remote_branch_check.status.success(),
        "remote task branch should be lease-deleted after merge"
    );

    // Idempotent replay with the same command_id returns the exact result without touching Git.
    let replayed = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: merge_cmd.clone(),
            review: rev.review.key.clone(),
        },
    )
    .unwrap();
    assert_eq!(replayed, merged);
    assert_eq!(
        run_git(&bare_origin, &["rev-parse", "refs/heads/main"]),
        origin_main
    );

    // Reusing command_id for another review fails with OperationReused.
    let err = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: merge_cmd,
            review: "RV-A999".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::OperationReused);

    // Fresh command_id on an already-merged review fails with Conflict("not_approved: ...").
    let err = dispatch_merge(
        &svc,
        &lead_merger,
        &ReviewMergeParams {
            command_id: uuid(61),
            review: rev.review.key,
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(err.message.starts_with("not_approved"), "{err:?}");
}
