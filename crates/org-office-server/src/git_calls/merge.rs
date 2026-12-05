//! `review.merge`: merges an approved code review's pinned head into the project's integration
//! branch. The merge commit keeps the reviewed tree (`head^{tree}`, parents `tip` and `head`),
//! so the head must already contain the integration tip (`stale_base` otherwise). The push is
//! leased on `tip`; only then does the office commit "review merged + task done" in one write,
//! followed by best-effort worktree cleanup / remote branch lease-delete.

use std::path::Path;

use org_git::{
    check_ref_format, cleanup_worktree, fetch_cache, AllowedProtocol, CleanupOptions,
    GitCredential, GitError, GitRunner, RemoteSpec,
};
use org_office::git::bare_cache_path;
use org_proto::reviews::{
    ReviewInspectParams, ReviewMergeParams, ReviewMergeResult, ReviewTargetKind,
};
use org_proto::{ApiError, ErrorCode};

use super::credentials::resolve_remote_spec;
use super::redaction::{
    map_git_error, map_office_error, map_remote_git_error, redact_git_error_for_log,
    scrub_git_log_text,
};
use super::GitService;

fn conflict(msg: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, msg)
}

pub(super) fn require_reviewed_tip(branch_tip: Option<&str>, head: &str) -> Result<(), ApiError> {
    if branch_tip != Some(head) {
        return Err(conflict("head_moved: the task branch is missing or moved past the approved head; resubmit and re-approve"));
    }
    Ok(())
}

fn bad_review(msg: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, msg)
}

impl GitService {
    pub(super) fn handle_review_merge(
        &self,
        member: &str,
        params: ReviewMergeParams,
    ) -> Result<ReviewMergeResult, ApiError> {
        // Idempotent replay pre-check (`ReceiptById`): answers retries without touching Git, and
        // refuses reused `command_id`s with mismatched parameters immediately.
        if let Some(replayed) = self
            .office
            .review_merge_replay(member, &params)
            .map_err(map_office_error)??
        {
            return Ok(replayed);
        }

        // Fail closed on merge authority (owner or single active `Leads` team) before revealing
        // review metadata or touching any repository cache.
        self.office
            .review_merge_authorize(member)
            .map_err(map_office_error)??;

        let inspected = self
            .office
            .review_inspect(
                member,
                ReviewInspectParams {
                    review: params.review.clone(),
                    fields: None,
                },
            )
            .map_err(map_office_error)??;
        let review = inspected.review;
        if review.target_kind != ReviewTargetKind::Code {
            return Err(bad_review("only a code review can be merged"));
        }
        let (Some(repo_id), Some(branch)) =
            (review.repository_id.as_deref(), review.branch.as_deref())
        else {
            return Err(bad_review(
                "only a code review with a repository and branch can be merged",
            ));
        };
        let head = inspected
            .rounds
            .iter()
            .find(|r| r.round_number == review.current_round)
            .and_then(|r| r.head_oid.clone())
            .ok_or_else(|| bad_review("the review round has no pinned head"))?;

        let project_id = match review.project_id.clone() {
            Some(pid) => Some(pid),
            None => match review.task_id.as_deref() {
                Some(tid) => self
                    .office
                    .task_git_context(member, tid)
                    .map_err(map_office_error)??
                    .project
                    .map(|p| p.id.to_string()),
                None => None,
            },
        }
        .ok_or_else(|| bad_review("the review's project does not link this repository"))?;

        let listed = self
            .office
            .list_repositories(Some(&project_id))
            .map_err(map_office_error)??;
        let entry = listed
            .into_iter()
            .find(|e| e.record.id.as_str() == repo_id)
            .ok_or_else(|| bad_review("the review's project does not link this repository"))?;
        let integration = entry
            .integration_branch
            .ok_or_else(|| bad_review("the review's project does not link this repository"))?;
        let repo = entry.record;

        // Dry-run the full `ReviewMergeOp` (including `TransitionTask::decide` checklist and
        // write-authority checks) via `Store::check` before any Git push.
        self.office
            .review_merge(member, params.clone(), &head, &head, &integration, true)
            .map_err(map_office_error)??;

        let remote = resolve_remote_spec(&self.office, &repo)?;
        let runner = self.runner()?;
        check_ref_format(&runner, &format!("refs/heads/{integration}")).map_err(map_git_error)?;
        check_ref_format(&runner, &format!("refs/heads/{branch}")).map_err(map_git_error)?;
        let bare = bare_cache_path(
            self.office.runtime_root(),
            &self.office.info().office_id,
            &repo.id,
        );
        let message = format!("Merge {branch} ({})", review.key);
        let sha = self
            .locks
            .with_lock(&bare, || -> Result<Result<String, ApiError>, GitError> {
                fetch_cache(&runner, &bare, &remote, false)?;
                let at = |args: &[&str]| {
                    runner.run(
                        Some(&bare),
                        None,
                        AllowedProtocol::None,
                        &GitCredential::None,
                        args,
                    )
                };
                let commit_of = |rev: &str| -> Result<Option<String>, GitError> {
                    let out = at(&[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("{rev}^{{commit}}"),
                    ])?;
                    Ok((out.status == 0).then(|| out.stdout.trim().to_owned()))
                };
                let is_ancestor = |a: &str, b: &str| -> Result<bool, GitError> {
                    Ok(at(&["merge-base", "--is-ancestor", a, b])?.status == 0)
                };
                let Some(tip) = commit_of(&format!("refs/remotes/origin/{integration}"))? else {
                    return Ok(Err(conflict(
                        "stale_base: the integration branch does not exist on the origin",
                    )));
                };
                let branch_tip = commit_of(&format!("refs/remotes/origin/{branch}"))?;
                if let Err(error) = require_reviewed_tip(branch_tip.as_deref(), &head) {
                    return Ok(Err(error));
                }
                if is_ancestor(&head, &tip)? {
                    return Ok(Ok(tip));
                }
                if !is_ancestor(&tip, &head)? {
                    return Ok(Err(conflict(
                        "stale_base: the integration branch moved; merge it into the task branch, resubmit and re-approve",
                    )));
                }
                let sha = runner
                    .run_checked(
                        Some(&bare),
                        None,
                        AllowedProtocol::None,
                        &GitCredential::None,
                        &[
                            "-c",
                            "user.name=Agentic Org",
                            "-c",
                            "user.email=office@agentic.org",
                            "commit-tree",
                            &format!("{head}^{{tree}}"),
                            "-p",
                            &tip,
                            "-p",
                            &head,
                            "-m",
                            &message,
                        ],
                    )?
                    .trim()
                    .to_owned();
                let lease = format!("--force-with-lease=refs/heads/{integration}:{tip}");
                let refspec = format!("{sha}:refs/heads/{integration}");
                let pushed = runner.run(
                    Some(&bare),
                    None,
                    remote.protocol,
                    &remote.credential,
                    &["push", &lease, "--", &remote.url, &refspec],
                )?;
                if pushed.status != 0 {
                    let stderr = pushed.stderr.trim().to_owned();
                    if stderr.contains("stale info") || stderr.contains("rejected") {
                        return Ok(Err(conflict(
                            "stale_base: the integration branch moved during the merge; retry",
                        )));
                    }
                    return Err(GitError::RemoteUnavailable(stderr));
                }
                at(&[
                    "update-ref",
                    &format!("refs/remotes/origin/{integration}"),
                    &sha,
                ])?;
                Ok(Ok(sha))
            })
            .map_err(|e| {
                map_remote_git_error(e, &remote, repo.key.as_deref().unwrap_or(repo.id.as_str()))
            })??;

        let merged = self
            .office
            .review_merge(member, params, &head, &sha, &integration, false)
            .map_err(map_office_error)??;
        self.live.record_mailbox_change();
        self.live.record_org_changed();

        self.best_effort_post_merge_cleanup(
            &runner,
            &bare,
            &remote,
            repo_id,
            review.task_id.as_deref(),
            branch,
            &integration,
            &head,
        );
        self.notify_cleanup_needed();

        Ok(merged)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "post-merge cleanup takes explicit runner, bare cache, remote, repo/task/branch/integration/head"
    )]
    fn best_effort_post_merge_cleanup(
        &self,
        runner: &GitRunner,
        bare: &Path,
        remote: &RemoteSpec,
        repo_id: &str,
        task_id: Option<&str>,
        branch: &str,
        integration: &str,
        head: &str,
    ) {
        let workspace = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .workspaces
                .iter()
                .find(|(_, w)| {
                    w.state == "active"
                        && w.repository_id == repo_id
                        && w.branch == branch
                        && task_id.is_none_or(|tid| w.task_id == tid)
                })
                .map(|(k, w)| (k.clone(), w.clone()))
        };

        let mut cleaned_ws_key: Option<String> = None;
        let lock_res = self.locks.with_lock(bare, || -> Result<(), GitError> {
            let mut remote_deleted = false;
            if let Some((ws_key, ws)) = workspace {
                if !ws.admin_dir_name.is_empty() {
                    match super::cleanup::inspect_worktree_path(Path::new(&ws.worktree_path)) {
                        super::cleanup::WorktreePathState::PresentDir(wt_path) => {
                            match cleanup_worktree(
                                runner,
                                bare,
                                &wt_path,
                                &ws.admin_dir_name,
                                remote,
                                branch,
                                integration,
                                CleanupOptions {
                                    approved_head: Some(head),
                                    base_commit: (!ws.base_commit.is_empty())
                                        .then_some(ws.base_commit.as_str()),
                                    shared_group: false,
                                },
                            ) {
                                Ok(cleaned) => {
                                    remote_deleted = true;
                                    super::cleanup::prune_empty_worktree_parents(
                                        &wt_path,
                                        &self
                                            .office
                                            .runtime_root()
                                            .join(&self.office.info().office_id)
                                            .join("teams"),
                                    );
                                    eprintln!(
                                        "agentic-org-office: review.merge cleaned worktree for {} ({}), freed {}",
                                        ws.task_key,
                                        branch,
                                        super::cleanup::format_bytes(cleaned.freed_bytes),
                                    );
                                    cleaned_ws_key = Some(ws_key);
                                }
                                Err(err) => {
                                    eprintln!(
                                        "agentic-org-office: review.merge best-effort worktree cleanup failed: {}",
                                        redact_git_error_for_log(&err)
                                    );
                                }
                            }
                        }
                        super::cleanup::WorktreePathState::Absent => {}
                        super::cleanup::WorktreePathState::InvalidOrError(reason) => {
                            eprintln!(
                                "agentic-org-office: review.merge refusing worktree cleanup for {} ({}): {}",
                                ws.task_key,
                                branch,
                                scrub_git_log_text(&reason)
                            );
                        }
                    }
                }
            }
            if !remote_deleted && branch.starts_with("task/") {
                let lease = format!("--force-with-lease=refs/heads/{branch}:{head}");
                let del_spec = format!(":refs/heads/{branch}");
                match runner.run(
                    Some(bare),
                    None,
                    remote.protocol,
                    &remote.credential,
                    &["push", &lease, "--", &remote.url, &del_spec],
                ) {
                    Ok(out) if out.status == 0 => {}
                    Ok(out) => {
                        let stderr = out.stderr.trim();
                        if !stderr.contains("remote ref does not exist") {
                            eprintln!(
                                "agentic-org-office: review.merge best-effort remote branch delete failed: {}",
                                scrub_git_log_text(stderr)
                            );
                        }
                    }
                    Err(err) => {
                        eprintln!(
                            "agentic-org-office: review.merge best-effort remote branch delete failed: {}",
                            redact_git_error_for_log(&err)
                        );
                    }
                }
            }
            Ok(())
        });
        if let Some(ws_key) = cleaned_ws_key {
            self.mark_workspace_cleaned(&ws_key, branch);
        }
        if let Err(err) = lock_res {
            eprintln!(
                "agentic-org-office: review.merge best-effort cleanup lock failed: {}",
                redact_git_error_for_log(&err)
            );
        }
    }
}
