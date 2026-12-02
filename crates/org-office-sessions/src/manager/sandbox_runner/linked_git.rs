//! Read-only proof of a selected registered worktree and its common hooks path.

use std::io::Read;
use std::path::{Path, PathBuf};

use org_agent_runtime::{SpecPath, VerifiedWorktreeHooks};
use org_office::git::OfficeGitState;
use org_proto::git::CacheStateWire;

use super::super::sandbox_rules::is_safe_worktree_admin_name;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LinkedGit {
    workspace: PathBuf,
    cache: PathBuf,
    admin: PathBuf,
}

pub(super) fn capture(
    runtime_root: &Path,
    office_id: &str,
    employee_id: &str,
    workspace: &SpecPath,
) -> Option<LinkedGit> {
    if !Path::new(workspace.as_str())
        .join(".git")
        .symlink_metadata()
        .is_ok_and(|entry| entry.is_file())
    {
        return None;
    }
    let state = OfficeGitState::load(runtime_root, office_id).ok()?;
    select(&state, runtime_root, office_id, employee_id, workspace)
}

fn select(
    state: &OfficeGitState,
    runtime_root: &Path,
    office_id: &str,
    employee_id: &str,
    workspace: &SpecPath,
) -> Option<LinkedGit> {
    let mut matching = state.workspaces.values().filter(|row| {
        row.office_id == office_id
            && row.employee_id == employee_id
            && row.state == "active"
            && row.worktree_path == workspace.as_str()
    });
    let row = matching.next()?;
    if matching.next().is_some()
        || !is_safe_worktree_admin_name(&row.repository_id)
        || !is_safe_worktree_admin_name(&row.admin_dir_name)
    {
        return None;
    }
    let cache = state.caches.get(&row.repository_id)?;
    if cache.state != CacheStateWire::Ready || cache.repository_id != row.repository_id {
        return None;
    }
    let expected_cache = runtime_root
        .join(office_id)
        .join("repositories")
        .join(format!("{}.git", row.repository_id));
    let expected_cache = expected_cache
        .canonicalize()
        .ok()
        .filter(|real| real == &expected_cache)?;
    if Path::new(cache.bare_path.as_deref()?) != expected_cache {
        return None;
    }
    let linked = LinkedGit {
        workspace: workspace.to_path_buf(),
        admin: expected_cache.join("worktrees").join(&row.admin_dir_name),
        cache: expected_cache,
    };
    linked.is_current().then_some(linked)
}

impl LinkedGit {
    pub(super) fn verified_hooks(&self) -> Option<VerifiedWorktreeHooks> {
        Some(VerifiedWorktreeHooks {
            git_pointer: SpecPath::new(&self.workspace.join(".git")).ok()?,
            common_hooks: SpecPath::new(&self.cache.join("hooks")).ok()?,
        })
    }

    pub(super) fn is_current(&self) -> bool {
        if ![&self.workspace, &self.cache, &self.admin]
            .into_iter()
            .all(|path| canonical_directory(path))
        {
            return false;
        }
        let hooks = self.cache.join("hooks");
        let safe_hooks = match hooks.symlink_metadata() {
            Ok(meta) => meta.is_dir(),
            Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        };
        safe_hooks
            && matches_file(
                &self.workspace,
                ".git",
                &format!("gitdir: {}\n", self.admin.display()),
            )
            && matches_file(&self.admin, "commondir", "../..\n")
            && matches_file(
                &self.admin,
                "gitdir",
                &format!("{}\n", self.workspace.join(".git").display()),
            )
    }
}

fn canonical_directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|entry| entry.is_dir())
        && path.canonicalize().is_ok_and(|real| real == path)
}

fn matches_file(root: &Path, name: &str, expected: &str) -> bool {
    let Ok(file) = org_platform::fs::open_regular_beneath(root, Path::new(name)) else {
        return false;
    };
    let mut bytes = Vec::with_capacity(expected.len() + 1);
    file.take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .is_ok()
        && bytes == expected.as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use org_office::git::{RepoCacheState, TaskWorkspaceRecord};

    #[test]
    fn only_the_selected_registered_worktree_and_exact_links_are_proven() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let cache = root.join("office/repositories/repo.git");
        let admin = cache.join("worktrees/known");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::create_dir(&workspace).unwrap();
        let wt = SpecPath::new(&workspace).unwrap();
        let mut state = OfficeGitState::default();
        state.caches.insert(
            "repo".into(),
            RepoCacheState {
                repository_id: "repo".into(),
                state: CacheStateWire::Ready,
                bare_path: Some(cache.display().to_string()),
                reason: None,
            },
        );
        state.workspaces.insert(
            "task:repo:agent".into(),
            TaskWorkspaceRecord {
                office_id: "office".into(),
                employee_id: "agent".into(),
                task_id: "task".into(),
                task_key: "T-A1".into(),
                repository_id: "repo".into(),
                repository_key: None,
                branch: "task/fixture".into(),
                worktree_path: workspace.display().to_string(),
                admin_dir_name: "known".into(),
                base_commit: "fixture".into(),
                pushed_head: None,
                state: "active".into(),
            },
        );
        let pointer = format!("gitdir: {}\n", admin.display());
        let backlink = format!("{}\n", workspace.join(".git").display());
        std::fs::write(workspace.join(".git"), &pointer).unwrap();
        std::fs::write(admin.join("gitdir"), &backlink).unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();

        let verified = select(&state, &root, "office", "agent", &wt).unwrap();
        assert_eq!(
            verified.verified_hooks().unwrap().common_hooks,
            SpecPath::new(&cache.join("hooks")).unwrap()
        );
        assert!(select(&state, &root, "office", "other-agent", &wt).is_none());
        let mut reassigned = state.clone();
        reassigned
            .workspaces
            .get_mut("task:repo:agent")
            .unwrap()
            .office_id = "another-office".into();
        assert!(select(&reassigned, &root, "office", "agent", &wt).is_none());
        assert_eq!(
            std::fs::read_to_string(workspace.join(".git")).unwrap(),
            pointer
        );
        assert_eq!(
            std::fs::read_to_string(admin.join("gitdir")).unwrap(),
            backlink
        );
        std::fs::write(admin.join("commondir"), "../wrong\n").unwrap();
        assert!(!verified.is_current());
        assert!(select(&state, &root, "office", "agent", &wt).is_none());
    }
}
