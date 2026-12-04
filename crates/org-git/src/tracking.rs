//! Publish remote-tracking refs from the office cache without opening task clones for writing.
//! Symbolic refs and their per-worktree targets stay loose when the task packs its local refs.

use std::{fs, path::Path};

use crate::{AllowedProtocol, GitCredential, GitError, GitRunner};

const TARGETS: &str = "refs/worktree/office-targets";
const LINKS: &str = "refs/worktree/office-links";
const ORIGIN: &str = "remotes/origin";

/// Ref directories attached to the task clone from the office cache.
pub(crate) fn is_shared_ref(name: &str) -> bool {
    name.starts_with("refs/remotes/origin/")
        || name.starts_with("refs/worktree/office-targets/remotes/origin/")
}

pub(crate) fn attach(cache: &Path, git: &Path) -> Result<(), GitError> {
    let cache = cache.canonicalize().map_err(|e| GitError::io(cache, e))?;
    for (local, shared) in links() {
        let local = git.join(local);
        let shared = cache.join(shared);
        fs::create_dir_all(&shared).map_err(|e| GitError::io(&shared, e))?;
        let parent = local.parent().expect("a Git ref has a parent");
        fs::create_dir_all(parent).map_err(|e| GitError::io(parent, e))?;
        if local.is_dir() {
            fs::remove_dir(&local).map_err(|e| GitError::io(&local, e))?;
        }
        std::os::unix::fs::symlink(&shared, &local).map_err(|e| GitError::io(local, e))?;
    }
    Ok(())
}

pub(crate) fn verify(cache: &Path, git: &Path) -> Result<(), GitError> {
    let cache = cache.canonicalize().map_err(|e| GitError::io(cache, e))?;
    for (local, shared) in links() {
        let local = git.join(local);
        if fs::read_link(&local).map_err(|e| GitError::io(&local, e))? != cache.join(shared) {
            return Err(GitError::SecurityViolation(
                "unexpected tracking ref directory".into(),
            ));
        }
    }
    Ok(())
}

fn links() -> impl Iterator<Item = (String, String)> {
    [
        (format!("refs/{ORIGIN}"), format!("{LINKS}/{ORIGIN}")),
        (TARGETS.to_owned(), TARGETS.to_owned()),
    ]
    .into_iter()
}

pub(crate) fn publish(runner: &GitRunner, cache: &Path) -> Result<(), GitError> {
    let run = |args: &[&str]| {
        runner.run_checked(
            Some(cache),
            None,
            AllowedProtocol::None,
            &GitCredential::None,
            args,
        )
    };
    let list = run(&[
        "for-each-ref",
        "--format=%(refname) %(objectname)",
        "refs/remotes/origin",
        TARGETS,
    ])?;
    let mut desired = std::collections::BTreeMap::new();
    let mut previous = std::collections::BTreeMap::new();
    for line in list.lines() {
        let Some((name, oid)) = line.split_once(' ') else {
            return Err(GitError::InvalidInput("malformed tracking ref".into()));
        };
        if let Some(name) = name.strip_prefix(TARGETS).and_then(|n| n.strip_prefix('/')) {
            previous.insert(name, oid);
        } else if let Some(name) = name.strip_prefix("refs/") {
            desired.insert(name, oid);
        }
    }
    for name in previous.keys().filter(|name| !desired.contains_key(**name)) {
        run(&["update-ref", "--no-deref", "-d", &format!("{LINKS}/{name}")])?;
        run(&["update-ref", "-d", &format!("{TARGETS}/{name}")])?;
    }
    for (name, oid) in desired {
        let target = format!("{TARGETS}/{name}");
        let link = format!("{LINKS}/{name}");
        if previous.get(name) != Some(&oid) {
            run(&["update-ref", &target, oid])?;
        }
        if !cache.join(&link).is_file() {
            run(&["symbolic-ref", &link, &target])?;
        }
    }
    Ok(())
}
