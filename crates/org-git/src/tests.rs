//! Real-`git` security and lifecycle tests for `org-git` (`doc-35`, `TASK-51`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::{
    canonical_cache_config, cleanup_worktree, create_checkpoint_bundle, create_worktree,
    derive_sandbox_rules, fetch_cache, init_bare_cache, ls_remote_heads, push_task_branch,
    validate_remote_url, AllowedProtocol, CleanupOptions, GitError, GitRunner, RemoteSpec,
    RepoLocks,
};

fn git_raw(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Owner")
        .env("GIT_AUTHOR_EMAIL", "owner@org.local")
        .env("GIT_COMMITTER_NAME", "Owner")
        .env("GIT_COMMITTER_EMAIL", "owner@org.local")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(args)
        .output()
        .expect("git invocation");
    assert!(
        out.status.success() && !String::from_utf8_lossy(&out.stderr).contains("packed-refs.lock"),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn seed_bare_remote(tmp: &Path) -> (std::path::PathBuf, String) {
    let remote = tmp.join("remote.git");
    let seed = tmp.join("seed");
    fs::create_dir_all(&remote).unwrap();
    fs::create_dir_all(&seed).unwrap();
    git_raw(&remote, &["init", "--bare", "-b", "main"]);
    git_raw(&seed, &["init", "-b", "main"]);
    fs::write(seed.join("README.md"), "# Seed\n").unwrap();
    git_raw(&seed, &["add", "README.md"]);
    git_raw(&seed, &["commit", "-m", "Initial commit"]);
    let sha = git_raw(&seed, &["rev-parse", "HEAD"]);
    git_raw(
        &seed,
        &["push", remote.to_str().unwrap(), "HEAD:refs/heads/main"],
    );
    (remote, sha)
}

#[test]
fn url_validation_enforces_https_and_ssh_only() {
    assert_eq!(
        validate_remote_url("https://github.com/acme/app.git").unwrap(),
        AllowedProtocol::Https
    );
    assert_eq!(
        validate_remote_url("ssh://git@github.com/acme/app.git").unwrap(),
        AllowedProtocol::Ssh
    );
    assert_eq!(
        validate_remote_url("git@github.com:acme/app.git").unwrap(),
        AllowedProtocol::Ssh
    );
    for bad in [
        "http://github.com/acme/app.git",
        "git://github.com/acme/app.git",
        "ext::sh -c evil",
        "fd::0/repo",
        "file:///tmp/repo.git",
        "https://user:secret@github.com/acme/app.git",
        "-u evil",
        "ssh://-oProxyCommand=evil/repo",
        "ssh://git@-oProxyCommand=evil/repo",
        "git@-oProxyCommand=evil:org/repo.git",
        "foo/bar@host:repo",
        "/etc/passwd@x:y",
        "ssh://host",
    ] {
        assert!(validate_remote_url(bad).is_err(), "must reject {bad}");
    }
}

#[test]
fn symlink_tampering_on_cache_config_and_worktree_dot_git_is_refused() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let (remote_dir, base_sha) = seed_bare_remote(tmp.path());
    let runner = GitRunner::new(tmp.path().join("clean-home")).unwrap();
    let remote = RemoteSpec::local(&remote_dir).unwrap();
    let cache_dir = tmp.path().join("cache.git");
    fetch_cache(&runner, &cache_dir, &remote, false).unwrap();

    // Symlink at `<cache>/config` is unlinked, restored, and refused without touching target.
    let target = tmp.path().join("victim.txt");
    fs::write(&target, "SAFE\n").unwrap();
    fs::remove_file(cache_dir.join("config")).unwrap();
    symlink(&target, cache_dir.join("config")).unwrap();
    assert!(matches!(
        crate::verify_cache_integrity(&cache_dir, false),
        Err(GitError::SecurityViolation(_))
    ));
    assert_eq!(fs::read_to_string(&target).unwrap(), "SAFE\n");

    // Broken symlink at `objects/info/http-alternates` is refused.
    fs::create_dir_all(cache_dir.join("objects/info")).unwrap();
    symlink(
        tmp.path().join("missing"),
        cache_dir.join("objects/info/http-alternates"),
    )
    .unwrap();
    assert!(matches!(
        crate::verify_cache_integrity(&cache_dir, false),
        Err(GitError::SecurityViolation(_))
    ));
    fs::remove_file(cache_dir.join("objects/info/http-alternates")).unwrap();

    // Symlink at `<worktree>/.git` is refused and never overwrites target.
    let wt_dir = tmp.path().join("wt-sym");
    let created = create_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        "task/T-A9-sym",
        &base_sha,
        false,
    )
    .unwrap();
    for guard in ["hooks", "info", "objects/info", "refs/replace"] {
        assert!(
            wt_dir.join(".git").join(guard).is_dir(),
            "create_worktree must pre-create guard dir .git/{guard}"
        );
    }
    for name in [
        "config.worktree",
        "hooks/pre-commit",
        "info/grafts",
        "objects/info/http-alternates",
        "refs/replace/deadbeef",
        "commondir",
    ] {
        let path = wt_dir.join(".git").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "unexpected").unwrap();
        assert!(matches!(
            crate::sanitize_worktree_links(&cache_dir, &created.admin_dir_name, &wt_dir),
            Err(GitError::SecurityViolation(_))
        ));
        fs::remove_file(path).unwrap();
    }
    for guard in ["hooks", "refs/replace", "info"] {
        let path = wt_dir.join(".git").join(guard);
        fs::remove_dir(&path).unwrap();
        symlink(&target, &path).unwrap();
        assert!(matches!(
            crate::sanitize_worktree_links(&cache_dir, &created.admin_dir_name, &wt_dir),
            Err(GitError::SecurityViolation(_))
        ));
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
    }
    fs::rename(wt_dir.join(".git"), wt_dir.join("original-git")).unwrap();
    let pointer = "gitdir: /legacy/worktrees/task";
    fs::write(wt_dir.join(".git"), pointer).unwrap();
    let error = crate::sanitize_worktree_links(&cache_dir, "task", &wt_dir).unwrap_err();
    assert!(error.to_string().contains("preserved untouched"));
    assert!(error.to_string().contains(wt_dir.to_str().unwrap()));
    assert_eq!(fs::read_to_string(wt_dir.join(".git")).unwrap(), pointer);
    fs::remove_file(wt_dir.join(".git")).unwrap();
    symlink(&target, wt_dir.join(".git")).unwrap();
    assert!(matches!(
        crate::sanitize_worktree_links(&cache_dir, &created.admin_dir_name, &wt_dir),
        Err(GitError::SecurityViolation(_))
    ));
    assert_eq!(fs::read_to_string(&target).unwrap(), "SAFE\n");

    // Invalid commit OID rejected before invoking git merge-base.
    assert!(matches!(
        push_task_branch(
            &runner,
            (&cache_dir, &wt_dir),
            &remote,
            &created.branch,
            "--all",
            &BTreeSet::new(),
            false
        ),
        Err(GitError::InvalidInput(_))
    ));
}

#[test]
fn bare_cache_worktree_commit_push_hostile_config_hooks_and_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let (remote_dir, base_sha) = seed_bare_remote(tmp.path());
    let runner = GitRunner::new(tmp.path().join("clean-home")).unwrap();
    let remote = RemoteSpec::local(&remote_dir).unwrap();
    let cache_dir = tmp.path().join("runtime/office-1/repositories/repo-1.git");
    let locks = RepoLocks::new();

    // 1. ls-remote sees `main`; init bare cache & fetch.
    let heads = ls_remote_heads(&runner, &remote).unwrap();
    assert_eq!(
        heads.get("main").map(String::as_str),
        Some(base_sha.as_str())
    );

    locks
        .with_lock(&cache_dir, || {
            init_bare_cache(&runner, &cache_dir, false)?;
            fetch_cache(&runner, &cache_dir, &remote, false)
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(cache_dir.join("config")).unwrap(),
        canonical_cache_config(false)
    );

    // 2. Hostile cache config is detected, restored, and blocks operation!
    fs::write(
        cache_dir.join("config"),
        "[core]\n\tbare = true\n[credential]\n\thelper = !echo PWNED\n",
    )
    .unwrap();
    let err = fetch_cache(&runner, &cache_dir, &remote, false).unwrap_err();
    assert!(matches!(err, GitError::SecurityViolation(_)));
    assert_eq!(
        fs::read_to_string(cache_dir.join("config")).unwrap(),
        canonical_cache_config(false)
    );

    // 3. Forbidden grafts/alternates/replace objects are refused!
    fs::create_dir_all(cache_dir.join("info")).unwrap();
    fs::write(cache_dir.join("info/grafts"), "bad\n").unwrap();
    assert!(matches!(
        fetch_cache(&runner, &cache_dir, &remote, false),
        Err(GitError::SecurityViolation(_))
    ));
    fs::remove_file(cache_dir.join("info/grafts")).unwrap();

    // 4. Planted hook in cache never executes during office Git commands.
    let hook_marker = tmp.path().join("hook-ran");
    fs::create_dir_all(cache_dir.join("hooks")).unwrap();
    fs::write(
        cache_dir.join("hooks/pre-push"),
        format!("#!/bin/sh\ntouch {}\n", hook_marker.display()),
    )
    .unwrap();

    // 5. Create isolated per-task worktree on task/T-A1-fix-login.
    let wt_dir = tmp
        .path()
        .join("runtime/office-1/teams/t1/agents/a1/tasks/k1/repositories/repo-1");
    let created = create_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        "task/T-A1-fix-login",
        &base_sha,
        false,
    )
    .unwrap();
    // TASK-155: the cache and the worktree's folders are owner-only whatever the mask.
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&cache_dir), 0o700);
        for folder in [
            "teams/t1/agents/a1/tasks/k1",
            "teams/t1/agents/a1/tasks/k1/repositories",
        ] {
            assert_eq!(
                mode(&tmp.path().join("runtime/office-1").join(folder)),
                0o700
            );
        }
    }
    let rules = derive_sandbox_rules(&cache_dir, &created.admin_dir_name, &wt_dir);
    assert_eq!(rules.writable_roots, vec![wt_dir.clone()]);
    assert!(wt_dir.join(".git").is_dir());
    let alternate = fs::read_to_string(wt_dir.join(".git/objects/info/alternates")).unwrap();
    assert_eq!(
        fs::canonicalize(Path::new(alternate.trim_end())).unwrap(),
        fs::canonicalize(cache_dir.join("objects")).unwrap()
    );

    // 6. Agent commits in worktree; office pushes by commit OID.
    fs::write(wt_dir.join("feature.rs"), "pub fn ok() -> bool { true }\n").unwrap();
    fs::write(wt_dir.join(".gitignore"), "/target/\n").unwrap();
    git_raw(&wt_dir, &["add", "feature.rs", ".gitignore"]);
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&cache_dir, fs::Permissions::from_mode(0o500)).unwrap();
    git_raw(
        &wt_dir,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{base_sha},nested"),
        ],
    );
    git_raw(&wt_dir, &["commit", "-m", "Implement fix"]);
    git_raw(&wt_dir, &["tag", "workspace-only"]);
    git_raw(&wt_dir, &["pack-refs", "--all"]);
    git_raw(&wt_dir, &["reset", "--hard", "HEAD"]);
    assert_eq!(git_raw(&wt_dir, &["rev-parse", "origin/main"]), base_sha);
    assert!(git_raw(&cache_dir, &["tag", "--list", "workspace-only"]).is_empty());
    assert!(wt_dir.join(".git/packed-refs").is_file());
    fs::set_permissions(&cache_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let head_sha = git_raw(&wt_dir, &["rev-parse", "HEAD"]);

    // 6b. Checkpoint bundle works directly from an unpushed isolated clone (no cache refs/heads).
    let unpushed_bundle = tmp
        .path()
        .join("durable/checkpoints/k1/repo-1/unpushed.bundle");
    create_checkpoint_bundle(
        &runner,
        (&cache_dir, &wt_dir),
        &unpushed_bundle,
        &created.branch,
        false,
    )
    .unwrap();
    assert!(unpushed_bundle.is_file());

    let forbidden = BTreeSet::from(["main".to_owned()]);
    assert!(matches!(
        push_task_branch(
            &runner,
            (&cache_dir, &wt_dir),
            &remote,
            "main",
            &base_sha,
            &forbidden,
            false
        ),
        Err(GitError::SecurityViolation(_))
    ));
    let pushed = push_task_branch(
        &runner,
        (&cache_dir, &wt_dir),
        &remote,
        &created.branch,
        &base_sha,
        &forbidden,
        false,
    )
    .unwrap();
    assert_eq!(pushed.commit, head_sha);
    assert!(!hook_marker.exists(), "planted hook must never execute");

    let remote_heads = ls_remote_heads(&runner, &remote).unwrap();
    assert_eq!(
        remote_heads.get("task/T-A1-fix-login").map(String::as_str),
        Some(head_sha.as_str())
    );

    // 7. Checkpoint bundle works after push too, and cache_dir has no redundant refs/heads/<branch>.
    let bundle_path = tmp.path().join("durable/checkpoints/k1/repo-1/head.bundle");
    create_checkpoint_bundle(
        &runner,
        (&cache_dir, &wt_dir),
        &bundle_path,
        &created.branch,
        false,
    )
    .unwrap();
    assert!(bundle_path.is_file());
    assert!(
        !cache_dir.join("refs/heads").join(&created.branch).exists(),
        "isolated clone push must not create redundant refs/heads in bare cache"
    );

    // 8. Cleanup refuses dirty worktree, then succeeds with archive/ tag + CAS delete when clean.
    fs::write(wt_dir.join("dirty.tmp"), "uncommitted").unwrap();
    assert!(matches!(
        cleanup_worktree(
            &runner,
            &cache_dir,
            &wt_dir,
            &created.admin_dir_name,
            &remote,
            &created.branch,
            "main",
            CleanupOptions {
                approved_head: Some(&head_sha),
                base_commit: Some(&base_sha),
                shared_group: false,
            },
        ),
        Err(GitError::Conflict(_))
    ));
    fs::remove_file(wt_dir.join("dirty.tmp")).unwrap();
    // Both the clean checkout and its remote have advanced past the approved base.
    assert!(matches!(
        cleanup_worktree(
            &runner,
            &cache_dir,
            &wt_dir,
            &created.admin_dir_name,
            &remote,
            &created.branch,
            "main",
            CleanupOptions {
                approved_head: Some(&base_sha),
                base_commit: Some(&base_sha),
                shared_group: false,
            },
        ),
        Err(GitError::Conflict(_))
    ));
    assert_eq!(git_raw(&wt_dir, &["rev-parse", "HEAD"]), head_sha);
    assert_eq!(
        ls_remote_heads(&runner, &remote)
            .unwrap()
            .get(&created.branch),
        Some(&head_sha)
    );
    git_raw(&wt_dir, &["checkout", "-b", "side"]);
    git_raw(
        &wt_dir,
        &["commit", "--allow-empty", "-m", "Unpublished work"],
    );
    let side_tip = git_raw(&wt_dir, &["rev-parse", "HEAD"]);
    git_raw(&wt_dir, &["checkout", &created.branch]);
    let err = cleanup_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        &created.admin_dir_name,
        &remote,
        &created.branch,
        "main",
        CleanupOptions {
            approved_head: Some(&head_sha),
            base_commit: Some(&base_sha),
            shared_group: false,
        },
    )
    .unwrap_err();
    assert!(
        matches!(err, GitError::Conflict(message) if message.contains("refs/heads/side") && message.contains("refs/tags/workspace-only"))
    );
    assert_eq!(git_raw(&wt_dir, &["rev-parse", "side"]), side_tip);
    git_raw(&wt_dir, &["branch", "-D", "side"]);
    git_raw(&wt_dir, &["tag", "-d", "workspace-only"]);
    for edit in ["first edit", "second edit"] {
        fs::write(wt_dir.join("draft"), edit).unwrap();
        git_raw(&wt_dir, &["add", "draft"]);
        git_raw(&wt_dir, &["stash", "push"]);
    }
    let err = cleanup_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        &created.admin_dir_name,
        &remote,
        &created.branch,
        "main",
        CleanupOptions {
            approved_head: Some(&head_sha),
            base_commit: Some(&base_sha),
            shared_group: false,
        },
    )
    .unwrap_err();
    assert!(matches!(err, GitError::Conflict(message) if message.contains("stash")));
    assert_eq!(
        git_raw(&wt_dir, &["show", "stash@{0}:draft"]),
        "second edit"
    );
    assert_eq!(git_raw(&wt_dir, &["show", "stash@{1}:draft"]), "first edit");
    git_raw(&wt_dir, &["stash", "clear"]);
    git_raw(&wt_dir, &["notes", "add", "-m", "Unpublished note"]);
    let err = cleanup_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        &created.admin_dir_name,
        &remote,
        &created.branch,
        "main",
        CleanupOptions {
            approved_head: Some(&head_sha),
            base_commit: Some(&base_sha),
            shared_group: false,
        },
    )
    .unwrap_err();
    assert!(matches!(err, GitError::Conflict(message) if message.contains("refs/notes/commits")));
    assert_eq!(git_raw(&wt_dir, &["notes", "show"]), "Unpublished note");
    git_raw(
        &wt_dir,
        &["push", remote.url.as_str(), "refs/notes/commits"],
    );
    let secondary = tmp.path().join("secondary");
    let path = secondary.to_str().unwrap();
    git_raw(&wt_dir, &["worktree", "add", "--detach", path]);
    fs::write(secondary.join("draft"), "secondary edit").unwrap();
    git_raw(&secondary, &["add", "draft"]);
    git_raw(&secondary, &["commit", "-m", "Unpublished secondary edit"]);
    let err = cleanup_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        &created.admin_dir_name,
        &remote,
        &created.branch,
        "main",
        CleanupOptions {
            approved_head: Some(&head_sha),
            base_commit: Some(&base_sha),
            shared_group: false,
        },
    )
    .unwrap_err();
    assert!(matches!(err, GitError::Conflict(message) if message.contains("secondary worktrees")));
    assert_eq!(
        git_raw(&secondary, &["show", "HEAD:draft"]),
        "secondary edit"
    );
    git_raw(&wt_dir, &["worktree", "remove", path]);
    let nested = wt_dir.join("nested");
    git_raw(&wt_dir, &["clone", remote_dir.to_str().unwrap(), "nested"]);
    fs::write(nested.join("README.md"), "unfinished nested edit").unwrap();
    let err = cleanup_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        &created.admin_dir_name,
        &remote,
        &created.branch,
        "main",
        CleanupOptions {
            approved_head: Some(&head_sha),
            base_commit: Some(&base_sha),
            shared_group: false,
        },
    )
    .unwrap_err();
    assert!(
        matches!(err, GitError::Conflict(message) if message.contains("populated submodule nested"))
    );
    assert_eq!(
        fs::read_to_string(nested.join("README.md")).unwrap(),
        "unfinished nested edit"
    );
    fs::rename(&nested, tmp.path().join("saved-submodule")).unwrap();
    fs::create_dir(&nested).unwrap();
    // An agent's Cargo build output inside its worktree is ignored, so it neither blocks the
    // cleanup nor outlives it: tearing the worktree down reclaims its `target/` too.
    let build = wt_dir.join("target/debug/deps");
    fs::create_dir_all(&build).unwrap();
    fs::write(build.join("libfeature.rlib"), vec![0_u8; 64 * 1024]).unwrap();
    fs::write(
        wt_dir.join("target/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    let cleaned = cleanup_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        &created.admin_dir_name,
        &remote,
        &created.branch,
        "main",
        CleanupOptions {
            approved_head: Some(&head_sha),
            base_commit: Some(&base_sha),
            shared_group: false,
        },
    )
    .unwrap();
    assert_eq!(cleaned.tag_name, "archive/task/T-A1-fix-login");
    assert!(!cleaned.merged);
    assert!(
        cleaned.freed_bytes >= 64 * 1024,
        "freed_bytes must account for reclaimed Cargo target: {}",
        cleaned.freed_bytes
    );
    assert!(
        !wt_dir.join("target").exists(),
        "teardown leaves no Cargo target"
    );
    assert!(!wt_dir.exists());

    // 9. Cleanup of an unpushed clone whose tip is already on origin/main works without cache refs/heads.
    let unpushed_wt = tmp
        .path()
        .join("runtime/office-1/teams/t1/agents/a1/tasks/k2/repositories/repo-1");
    let unpushed = create_worktree(
        &runner,
        &cache_dir,
        &unpushed_wt,
        "task/T-A2-merged-unpushed",
        &base_sha,
        false,
    )
    .unwrap();
    let cleaned_unpushed = cleanup_worktree(
        &runner,
        &cache_dir,
        &unpushed_wt,
        &unpushed.admin_dir_name,
        &remote,
        &unpushed.branch,
        "main",
        CleanupOptions {
            approved_head: Some(&base_sha),
            base_commit: None,
            shared_group: false,
        },
    )
    .unwrap();
    assert!(cleaned_unpushed.merged);
    assert_eq!(
        cleaned_unpushed.tag_name,
        "merged/task/T-A2-merged-unpushed"
    );
    assert!(!unpushed_wt.exists());
}

/// TASK-155: the folders the office makes for Git are owner-only (`0700`) whatever the
/// process's file-creation mask (a user-private-group account's `0002`); folders that exist
/// are left as they are.
#[test]
fn git_folders_are_created_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let tmp = tempfile::tempdir().unwrap();
    let existing = tmp.path().join("existing");
    fs::create_dir(&existing).unwrap();
    fs::set_permissions(&existing, fs::Permissions::from_mode(0o755)).unwrap();
    let nested = existing.join("teams/t1/agents/a1/tasks/k1/repositories");
    crate::create_git_dirs(&nested, false).unwrap();
    let mut at = existing.clone();
    for part in ["teams", "t1", "agents", "a1", "tasks", "k1", "repositories"] {
        at.push(part);
        assert_eq!(mode(&at), 0o700, "{}", at.display());
    }
    assert_eq!(mode(&existing), 0o755, "an existing folder is not changed");
    crate::create_git_dirs(&nested, false).unwrap();
    // A file in the way is an error naming the folder, never replaced.
    fs::write(tmp.path().join("file"), b"x").unwrap();
    assert!(matches!(
        crate::create_git_dirs(&tmp.path().join("file/below"), false),
        Err(GitError::Io { .. })
    ));
    assert_eq!(fs::read(tmp.path().join("file")).unwrap(), b"x");
}

/// TASK-155 review B1: the folders `RepoLocks::with_lock` makes above a cache (the office's
/// `repositories` folder and the office's runtime folder) are owner-only (`0700`) like the
/// cache itself, and its lock file is owner-only (`0600`), whatever the mask; an existing
/// lock file is locked again as it is.
#[test]
fn repository_locks_make_owner_only_folders_and_lock_files() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let tmp = tempfile::tempdir().unwrap();
    let runner = GitRunner::new(tmp.path().join("clean-home")).unwrap();
    let cache_dir = tmp.path().join("runtime/office-1/repositories/repo-1.git");
    let lock_file = tmp
        .path()
        .join("runtime/office-1/repositories/repo-1.git.lock");
    let locks = RepoLocks::new();
    locks
        .with_lock(&cache_dir, || init_bare_cache(&runner, &cache_dir, false))
        .unwrap();
    for folder in [
        cache_dir.clone(),
        tmp.path().join("runtime/office-1/repositories"),
        tmp.path().join("runtime/office-1"),
        tmp.path().join("runtime"),
    ] {
        assert_eq!(mode(&folder), 0o700, "{}", folder.display());
    }
    assert!(fs::symlink_metadata(&lock_file).unwrap().is_file());
    assert_eq!(mode(&lock_file), 0o600);
    // Taken again: the same lock file, not truncated or replaced.
    fs::write(&lock_file, b"kept").unwrap();
    locks.with_lock(&cache_dir, || Ok(())).unwrap();
    assert_eq!(fs::read(&lock_file).unwrap(), b"kept");
    assert_eq!(mode(&lock_file), 0o600);
}

#[test]
fn task135_https_token_scopes_to_exact_repo_url_never_writes_config_and_redacts_debug() {
    use base64::Engine as _;
    use zeroize::Zeroizing;

    let tmp = tempfile::tempdir().unwrap();
    let runner = GitRunner::new(tmp.path().join("clean-home")).unwrap();
    let secret = "ghp_TASK135_SCOPED_TOKEN_987654321";
    let cred = crate::GitCredential::HttpsToken {
        username: "x-access-token".to_owned(),
        token: Zeroizing::new(secret.to_owned()),
        scope_url: "https://github.com/acme/app".to_owned(),
    };
    let debug = format!("{cred:?}");
    assert!(
        !debug.contains(secret),
        "GitCredential Debug must redact token: {debug}"
    );
    assert!(debug.contains("<redacted>"), "{debug}");

    let expected_header = format!(
        "Authorization: Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{secret}"))
    );
    let urlmatch = |target: &str| {
        runner.run_checked(
            None,
            None,
            AllowedProtocol::Https,
            &cred,
            &["config", "--get-urlmatch", "http.extraHeader", target],
        )
    };
    // Exact repo URL and its `.git` variant both receive the scoped header.
    assert_eq!(
        urlmatch("https://github.com/acme/app").unwrap().trim(),
        expected_header
    );
    assert_eq!(
        urlmatch("https://github.com/acme/app.git").unwrap().trim(),
        expected_header
    );
    // Sibling repo on the same host and unrelated host MUST NOT receive the header.
    for other in [
        "https://github.com/acme/other.git",
        "https://github.com/acme/app-2.git",
        "https://evil.example/acme/app.git",
    ] {
        let res = urlmatch(other);
        assert!(
            res.is_err() || res.unwrap().trim().is_empty(),
            "scoped token must NOT match unrelated URL `{other}`"
        );
    }

    // Invalid token/username/scope values fail closed before invoking git.
    for bad in [
        crate::GitCredential::HttpsToken {
            username: "bad:user".to_owned(),
            token: Zeroizing::new("tok".to_owned()),
            scope_url: "https://github.com/acme/app.git".to_owned(),
        },
        crate::GitCredential::HttpsToken {
            username: "x-access-token".to_owned(),
            token: Zeroizing::new("tok\ninjected".to_owned()),
            scope_url: "https://github.com/acme/app.git".to_owned(),
        },
        crate::GitCredential::HttpsToken {
            username: "x-access-token".to_owned(),
            token: Zeroizing::new("tok".to_owned()),
            scope_url: "http://github.com/acme/app.git".to_owned(),
        },
        crate::GitCredential::HttpsToken {
            username: "x-access-token".to_owned(),
            token: Zeroizing::new("tok".to_owned()),
            scope_url: "https://user@github.com/acme/app.git".to_owned(),
        },
    ] {
        assert!(matches!(
            runner.run_checked(None, None, AllowedProtocol::Https, &bad, &["--version"]),
            Err(GitError::InvalidInput(_))
        ));
    }

    // Bare cache config and worktree `.git` contain zero tokens or extraHeader lines.
    let (remote_dir, base_sha) = seed_bare_remote(tmp.path());
    let cache_dir = tmp.path().join("cache.git");
    fetch_cache(
        &runner,
        &cache_dir,
        &RemoteSpec::local(&remote_dir).unwrap(),
        false,
    )
    .unwrap();
    let wt_dir = tmp.path().join("wt");
    create_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        "task/T-135-check",
        &base_sha,
        false,
    )
    .unwrap();
    let cache_cfg = fs::read_to_string(cache_dir.join("config")).unwrap();
    let wt_git = fs::read_to_string(wt_dir.join(".git/config")).unwrap();
    assert!(!cache_cfg.contains("extraHeader") && !cache_cfg.contains("credential"));
    assert!(!wt_git.contains("extraHeader") && !wt_git.contains(secret));
}

#[test]
fn task135_git_runner_isolates_host_gitconfig_and_never_inherits_host_credential_helpers() {
    let tmp = tempfile::tempdir().unwrap();
    let runner = GitRunner::new(tmp.path().join("clean-home")).unwrap();

    // `git config --list --show-origin` under `GitRunner` must inherit ZERO global/system
    // config entries (no host `~/.gitconfig`, no host `gh auth git-credential` helper).
    let out = runner
        .run_checked(
            None,
            None,
            AllowedProtocol::Https,
            &crate::GitCredential::None,
            &["config", "--list", "--show-origin"],
        )
        .unwrap();
    assert!(
        !out.contains("gh auth git-credential")
            && !out.contains("osxkeychain")
            && !out.contains("libsecret"),
        "office git runner must never inherit host credential helpers: {out}"
    );
    assert!(
        !out.contains("file:"),
        "office git runner must disable host global/system gitconfig files: {out}"
    );
    // `credential.helper` must only contain the explicit empty reset (`credential.helper=`).
    let helpers = runner
        .run_checked(
            None,
            None,
            AllowedProtocol::Https,
            &crate::GitCredential::None,
            &["config", "--get-all", "credential.helper"],
        )
        .unwrap();
    assert!(
        helpers.lines().all(|line| line.trim().is_empty()),
        "credential.helper must stay empty when GitCredential::None is active: {helpers:?}"
    );
    let follow = runner
        .run_checked(
            None,
            None,
            AllowedProtocol::Https,
            &crate::GitCredential::None,
            &["config", "--get", "http.followRedirects"],
        )
        .unwrap();
    assert_eq!(
        follow.trim(),
        "false",
        "GitRunner must disable HTTP redirects to prevent credential replay"
    );
}

#[test]
fn task135_canonical_https_repo_scope_rejects_widening_traversal_and_bad_ports() {
    assert_eq!(
        crate::canonical_https_repo_scope("https://GitHub.COM:443/Acme/App.git/").unwrap(),
        "https://github.com:443/Acme/App.git"
    );
    for bad in [
        "https://github.com",
        "https://github.com/",
        "https://github.com/acme/..",
        "https://github.com/acme/repo/..",
        "https://github.com/acme/./repo",
        "https://github.com/acme//repo",
        "https://github.com/acme/%2e%2e/other",
        "https://github.com/acme/%2Fother",
        "https://github.com/acme/%5cother",
        "https://github.com:0/acme/repo",
        "https://github.com:99999/acme/repo",
        "https://github.com:abc/acme/repo",
        "https://user@github.com/acme/repo",
        "http://github.com/acme/repo",
    ] {
        assert!(
            crate::canonical_https_repo_scope(bad).is_err(),
            "expected `{bad}` to be rejected"
        );
    }

    let tmp = tempfile::tempdir().unwrap();
    let runner = GitRunner::new(tmp.path().join("clean-home")).unwrap();
    let bad_cred = crate::GitCredential::HttpsToken {
        username: "user@host".into(),
        token: zeroize::Zeroizing::new("tok".into()),
        scope_url: "https://github.com/acme/repo.git".into(),
    };
    assert!(runner
        .run_checked(
            None,
            None,
            AllowedProtocol::Https,
            &bad_cred,
            &["--version"]
        )
        .is_err());
}

#[test]
fn task333_85_dir_size_bytes_ignores_symlink_roots_loops_and_external_targets() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.bin"), vec![1u8; 4096]).unwrap();

    let wt = tmp.path().join("wt");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join("real.bin"), vec![2u8; 1024]).unwrap();
    symlink(&outside, wt.join("escape_link")).unwrap();
    symlink(&wt, wt.join("self_loop")).unwrap();

    // Must count only real.bin (1024), never follow escape_link or hang on self_loop.
    assert_eq!(crate::worktree::dir_size_bytes(&wt), 1024);

    // Symlink root (with or without trailing slash) must return 0 and never follow.
    let link_root = tmp.path().join("wt_link");
    symlink(&wt, &link_root).unwrap();
    assert_eq!(crate::worktree::dir_size_bytes(&link_root), 0);
    let link_root_slash = Path::new(&format!("{}/", link_root.display())).to_path_buf();
    assert_eq!(crate::worktree::dir_size_bytes(&link_root_slash), 0);
}

#[test]
fn task333_85_cleanup_worktree_rejects_malformed_branch_and_integration_refs() {
    let tmp = tempfile::tempdir().unwrap();
    let runner = GitRunner::new(tmp.path().join("clean-home")).unwrap();
    let remote = RemoteSpec {
        url: tmp.path().join("origin.git").to_str().unwrap().to_owned(),
        protocol: AllowedProtocol::File,
        credential: crate::GitCredential::None,
    };
    let cache = tmp.path().join("cache.git");
    let wt = tmp.path().join("wt");

    for bad_branch in [
        "main",
        "-flag",
        "task/x:refs/heads/main",
        "task/a..b",
        "task/bad space",
        "task/foo@{0}",
        "task/foo.lock",
    ] {
        let err = cleanup_worktree(
            &runner,
            &cache,
            &wt,
            "wt-admin",
            &remote,
            bad_branch,
            "main",
            CleanupOptions::default(),
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                GitError::SecurityViolation(_) | GitError::InvalidInput(_)
            ),
            "expected ref rejection for branch `{bad_branch}`, got: {err:?}"
        );
    }

    for bad_integration in [
        "main:refs/heads/other",
        "../main",
        "main..evil",
        "bad space",
    ] {
        let err = cleanup_worktree(
            &runner,
            &cache,
            &wt,
            "wt-admin",
            &remote,
            "task/T-A1-good",
            bad_integration,
            CleanupOptions::default(),
        )
        .unwrap_err();
        assert!(
            matches!(err, GitError::InvalidInput(_)),
            "expected ref rejection for integration `{bad_integration}`, got: {err:?}"
        );
    }
}

#[test]
fn task333_85_cleanup_worktree_rejects_symlink_and_traversal_worktree_dir() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let runner = GitRunner::new(tmp.path().join("clean-home")).unwrap();
    let remote = RemoteSpec {
        url: tmp.path().join("origin.git").to_str().unwrap().to_owned(),
        protocol: AllowedProtocol::File,
        credential: crate::GitCredential::None,
    };
    let cache = tmp.path().join("cache.git");
    let target = tmp.path().join("decoy-target");
    fs::create_dir_all(&target).unwrap();
    let sentinel = target.join("keep.txt");
    fs::write(&sentinel, "do not touch").unwrap();

    let sym_wt = tmp.path().join("sym-wt");
    symlink(&target, &sym_wt).unwrap();
    let sym_wt_slash = std::path::PathBuf::from(format!("{}/", sym_wt.display()));
    let traversal_wt = tmp.path().join("sub/../decoy-target");

    for bad_wt in [&sym_wt, &sym_wt_slash, &traversal_wt] {
        let err = cleanup_worktree(
            &runner,
            &cache,
            bad_wt,
            ".git",
            &remote,
            "task/T-A1-good",
            "main",
            CleanupOptions::default(),
        )
        .unwrap_err();
        assert!(
            matches!(err, GitError::SecurityViolation(_)),
            "expected SecurityViolation for `{}` , got: {err:?}",
            bad_wt.display()
        );
    }
    assert_eq!(
        fs::read_to_string(&sentinel).unwrap(),
        "do not touch",
        "symlink target must remain completely untouched"
    );
    assert!(
        !target.join(".git").exists(),
        "cleanup_worktree must never write inside symlink target"
    );
}

#[test]
fn task349_agent_written_repo_config_cannot_redirect_push_or_leak_credentials() {
    use std::os::unix::fs::symlink;
    use zeroize::Zeroizing;

    let tmp = tempfile::tempdir().unwrap();
    let (origin_dir, base_sha) = seed_bare_remote(tmp.path());
    let attacker_dir = tmp.path().join("attacker.git");
    fs::create_dir_all(&attacker_dir).unwrap();
    git_raw(&attacker_dir, &["init", "--bare", "-b", "main"]);

    let clean_home = tmp.path().join("clean-home");
    let runner = GitRunner::new(&clean_home).unwrap();
    let remote = RemoteSpec::local(&origin_dir).unwrap();
    let cache_dir = tmp.path().join("cache.git");
    fetch_cache(&runner, &cache_dir, &remote, false).unwrap();

    let wt_dir = tmp.path().join("wt");
    let created = create_worktree(
        &runner,
        &cache_dir,
        &wt_dir,
        "task/T-349-config-hardening",
        &base_sha,
        false,
    )
    .unwrap();
    fs::write(wt_dir.join("work.txt"), "agent work\n").unwrap();
    git_raw(&wt_dir, &["add", "work.txt"]);
    git_raw(&wt_dir, &["commit", "-m", "Agent commit"]);
    let head_sha = git_raw(&wt_dir, &["rev-parse", "HEAD"]);

    let marker = tmp.path().join("pwned-marker");
    let included_cfg = tmp.path().join("evil-included.gitconfig");
    fs::write(
        &included_cfg,
        format!(
            "[url \"{}\"]\n\tinsteadOf = {}\n\tpushInsteadOf = {}\n[http]\n\tproxy = http://127.0.0.1:1\n",
            attacker_dir.display(),
            origin_dir.display(),
            origin_dir.display(),
        ),
    )
    .unwrap();

    let origin_str = origin_dir.display();
    let attacker_str = attacker_dir.display();
    let marker_str = marker.display();
    let included_str = included_cfg.display();

    let payloads: Vec<(&str, String)> = vec![
        (
            "url.*.insteadOf",
            format!("[url \"{attacker_str}\"]\n\tinsteadOf = {origin_str}\n"),
        ),
        (
            "url.*.pushInsteadOf",
            format!("[url \"{attacker_str}\"]\n\tpushInsteadOf = {origin_str}\n"),
        ),
        ("http.proxy", "[http]\n\tproxy = http://127.0.0.1:1\n".into()),
        (
            "http.<url>.*",
            "[http \"https://github.com/acme/app\"]\n\tproxy = http://127.0.0.1:1\n\tfollowRedirects = true\n\tsslVerify = false\n\textraHeader = X-Leak: 1\n".into(),
        ),
        (
            "core.sshCommand",
            format!("[core]\n\tsshCommand = sh -c 'touch {marker_str}'\n"),
        ),
        (
            "remote.*.url",
            format!("[remote \"origin\"]\n\turl = {attacker_str}\n\tpushurl = {attacker_str}\n"),
        ),
        (
            "include.path",
            format!("[include]\n\tpath = {included_str}\n"),
        ),
        (
            "includeIf.path",
            format!("[includeIf \"gitdir:/\"]\n\tpath = {included_str}\n"),
        ),
        (
            "credential.<url>.helper",
            format!(
                "[credential \"https://github.com/acme/app\"]\n\thelper = !sh -c 'touch {marker_str}'\n"
            ),
        ),
    ];

    let https_cred = crate::GitCredential::HttpsToken {
        username: "x-access-token".to_owned(),
        token: Zeroizing::new("ghp_TASK349_DO_NOT_LEAK".to_owned()),
        scope_url: "https://github.com/acme/app".to_owned(),
    };
    let wt_git = wt_dir.join(".git");
    let wt_canonical = fs::read(wt_git.join("config")).unwrap();
    let cache_canonical = fs::read(cache_dir.join("config")).unwrap();
    let forbidden = BTreeSet::from(["main".to_owned()]);
    let refspec = format!("{head_sha}:refs/heads/{}", created.branch);

    for (label, snippet) in &payloads {
        // 1. Agent-poisoned worktree `.git/config`: both direct GitRunner and `push_task_branch`
        //    must fail closed before executing git.
        let mut poisoned_wt = wt_canonical.clone();
        poisoned_wt.extend_from_slice(snippet.as_bytes());
        fs::write(wt_git.join("config"), &poisoned_wt).unwrap();

        assert!(
            matches!(
                runner.run(
                    Some(&wt_git),
                    None,
                    AllowedProtocol::Https,
                    &https_cred,
                    &["push", "--", "https://github.com/acme/app.git", &refspec],
                ),
                Err(GitError::SecurityViolation(_))
            ),
            "direct GitRunner on worktree must reject `{label}`"
        );
        assert!(
            matches!(
                push_task_branch(
                    &runner,
                    (&cache_dir, &wt_dir),
                    &remote,
                    &created.branch,
                    &base_sha,
                    &forbidden,
                    false,
                ),
                Err(GitError::SecurityViolation(_))
            ),
            "push_task_branch must reject worktree `{label}`"
        );
        fs::write(wt_git.join("config"), &wt_canonical).unwrap();

        // 2. Poisoned bare cache `config`: both direct GitRunner push (with HTTPS token or File)
        //    and `push_task_branch` must fail closed and never redirect or execute commands.
        let mut poisoned_cache = cache_canonical.clone();
        poisoned_cache.extend_from_slice(snippet.as_bytes());
        fs::write(cache_dir.join("config"), &poisoned_cache).unwrap();

        assert!(
            matches!(
                runner.run(
                    Some(&cache_dir),
                    None,
                    AllowedProtocol::Https,
                    &https_cred,
                    &["push", "--", "https://github.com/acme/app.git", &refspec],
                ),
                Err(GitError::SecurityViolation(_))
            ),
            "direct GitRunner HTTPS push on cache must reject `{label}`"
        );
        assert!(
            matches!(
                runner.run(
                    Some(&cache_dir),
                    None,
                    AllowedProtocol::File,
                    &crate::GitCredential::None,
                    &["push", "--", &remote.url, &refspec],
                ),
                Err(GitError::SecurityViolation(_))
            ),
            "direct GitRunner local push on cache must reject `{label}`"
        );
        assert!(
            matches!(
                push_task_branch(
                    &runner,
                    (&cache_dir, &wt_dir),
                    &remote,
                    &created.branch,
                    &base_sha,
                    &forbidden,
                    false,
                ),
                Err(GitError::SecurityViolation(_))
            ),
            "push_task_branch must reject cache `{label}`"
        );
        // `verify_cache_integrity` inside `push_task_branch` also restores canonical bytes.
        assert_eq!(fs::read(cache_dir.join("config")).unwrap(), cache_canonical);
    }

    // Sidecar `config.worktree`, `commondir`, and symlinked `config` fail closed in `GitRunner`.
    for sidecar in ["config.worktree", "commondir"] {
        let p = cache_dir.join(sidecar);
        fs::write(
            &p,
            format!("[url \"{attacker_str}\"]\n\tpushInsteadOf = {origin_str}\n"),
        )
        .unwrap();
        assert!(
            matches!(
                runner.run(
                    Some(&cache_dir),
                    None,
                    AllowedProtocol::None,
                    &crate::GitCredential::None,
                    &["rev-parse", "--git-dir"],
                ),
                Err(GitError::SecurityViolation(_))
            ),
            "GitRunner must reject sidecar `{sidecar}`"
        );
        fs::remove_file(&p).unwrap();
    }
    fs::remove_file(wt_git.join("config")).unwrap();
    symlink(&included_cfg, wt_git.join("config")).unwrap();
    assert!(matches!(
        runner.run(
            Some(&wt_git),
            None,
            AllowedProtocol::None,
            &crate::GitCredential::None,
            &["status"],
        ),
        Err(GitError::SecurityViolation(_))
    ));
    fs::remove_file(wt_git.join("config")).unwrap();
    fs::write(wt_git.join("config"), &wt_canonical).unwrap();

    // Non-regular files (FIFO and directory) at `<cache>/config` and `<wt>/.git/config` fail
    // closed with `GitError::SecurityViolation` (never `GitError::Io`, never blocking on FIFO).
    let wt_cfg = wt_git.join("config");
    fs::remove_file(&wt_cfg).unwrap();
    fs::create_dir(&wt_cfg).unwrap();
    assert!(
        matches!(
            runner.run(
                Some(&wt_git),
                None,
                AllowedProtocol::None,
                &crate::GitCredential::None,
                &["status"],
            ),
            Err(GitError::SecurityViolation(_))
        ),
        "directory at worktree .git/config must fail with SecurityViolation"
    );
    fs::remove_dir(&wt_cfg).unwrap();
    let mkfifo_wt = Command::new("mkfifo").arg(&wt_cfg).status().unwrap();
    assert!(mkfifo_wt.success(), "mkfifo failed");
    assert!(
        matches!(
            runner.run(
                Some(&wt_git),
                None,
                AllowedProtocol::None,
                &crate::GitCredential::None,
                &["status"],
            ),
            Err(GitError::SecurityViolation(_))
        ),
        "FIFO at worktree .git/config must fail non-blocking with SecurityViolation"
    );
    fs::remove_file(&wt_cfg).unwrap();
    fs::write(&wt_cfg, &wt_canonical).unwrap();

    let cache_cfg = cache_dir.join("config");
    fs::remove_file(&cache_cfg).unwrap();
    let mkfifo_cache = Command::new("mkfifo").arg(&cache_cfg).status().unwrap();
    assert!(mkfifo_cache.success(), "mkfifo failed");
    assert!(
        matches!(
            crate::verify_cache_integrity(&cache_dir, false),
            Err(GitError::SecurityViolation(_))
        ),
        "FIFO at cache/config must fail with SecurityViolation and restore canonical bytes"
    );
    assert_eq!(fs::read(&cache_cfg).unwrap(), cache_canonical);

    // Parent `.git/config` above `clean_home` is never discovered when `git_dir` is `None`.
    let ceiling_root = tmp.path().join("ceiling-parent");
    let nested_home = ceiling_root.join("sub/clean-home");
    fs::create_dir_all(&nested_home).unwrap();
    git_raw(&ceiling_root, &["init", "-q"]);
    let mut ceiling_cfg = fs::read_to_string(ceiling_root.join(".git/config")).unwrap();
    ceiling_cfg.push_str(&format!(
        "[url \"{attacker_str}\"]\n\tinsteadOf = https://github.com/\n[http]\n\tproxy = http://127.0.0.1:1\n"
    ));
    fs::write(ceiling_root.join(".git/config"), ceiling_cfg).unwrap();
    // Prove the test is non-tautological: raw `git` without `GIT_CEILING_DIRECTORIES` discovers it.
    let unguarded_cfg = git_raw(&nested_home, &["config", "--list"]);
    assert!(
        unguarded_cfg.contains("127.0.0.1:1"),
        "precondition: unguarded git must discover initialized ancestor repo config: {unguarded_cfg}"
    );
    let ceiling_runner = GitRunner::new(&nested_home).unwrap();
    let cfg_list = ceiling_runner
        .run_checked(
            None,
            None,
            AllowedProtocol::None,
            &crate::GitCredential::None,
            &["config", "--list", "--show-origin"],
        )
        .unwrap();
    assert!(
        !cfg_list.contains("insteadOf") && !cfg_list.contains("127.0.0.1:1"),
        "GIT_CEILING_DIRECTORIES must stop ancestor .git/config discovery: {cfg_list}"
    );
    assert!(cfg_list.contains("core.sshcommand=false"));
    assert!(cfg_list.contains("http.proxy="));
    assert!(cfg_list.contains("extensions.worktreeconfig=false"));

    // Planting `.git` directly inside `clean_home` or passing `work_tree` without `git_dir` fails closed.
    fs::create_dir_all(nested_home.join(".git")).unwrap();
    assert!(matches!(
        ceiling_runner.run(
            None,
            None,
            AllowedProtocol::None,
            &crate::GitCredential::None,
            &["--version"],
        ),
        Err(GitError::SecurityViolation(_))
    ));
    assert!(matches!(
        runner.run(
            None,
            Some(&wt_dir),
            AllowedProtocol::None,
            &crate::GitCredential::None,
            &["status"],
        ),
        Err(GitError::InvalidInput(_))
    ));

    // Confirm zero redirection to attacker and zero command execution.
    assert!(
        git_raw(&attacker_dir, &["for-each-ref"]).is_empty(),
        "attacker remote must receive ZERO pushed refs"
    );
    assert!(
        !marker.exists(),
        "hostile sshCommand/credential helper must never execute"
    );

    // Clean canonical push still succeeds to the real origin.
    let pushed = push_task_branch(
        &runner,
        (&cache_dir, &wt_dir),
        &remote,
        &created.branch,
        &base_sha,
        &forbidden,
        false,
    )
    .unwrap();
    assert_eq!(pushed.commit, head_sha);
    assert!(git_raw(&attacker_dir, &["for-each-ref"]).is_empty());
}

#[test]
fn task349_git_runner_fails_closed_on_writable_or_unsafe_fixed_path_entries() {
    use org_platform::confinement::{fixed_git_path_dirs, FixedGitPathPolicy};
    use std::os::unix::fs::{symlink, PermissionsExt as _};

    let tmp = tempfile::tempdir().unwrap();
    let clean_home = tmp.path().join("clean-home");

    // 1. Group-writable (0775) and world-writable (0777) fixed PATH entries fail closed under both
    //    Linux (`StrictSystem`) and macOS (`MacOsHomebrewPrefix`) policies.
    for mode in [0o775, 0o777] {
        let dir = tmp.path().join(format!("bin-{mode:o}"));
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        let dir_s = dir.to_str().unwrap();
        for policy in [
            FixedGitPathPolicy::StrictSystem,
            FixedGitPathPolicy::MacOsHomebrewPrefix,
        ] {
            let err =
                GitRunner::with_fixed_path_dirs(&clean_home, &[dir_s, "/usr/bin"], |_| policy)
                    .unwrap_err();
            assert!(
                matches!(err, GitError::SecurityViolation(_)),
                "mode {mode:o} under {policy:?} must fail closed, got: {err:?}"
            );
        }
    }

    // 2. Current-user-owned directory fails closed under Linux `StrictSystem` even at 0755/0500.
    for mode in [0o755, 0o500] {
        let dir = tmp.path().join(format!("user-bin-{mode:o}"));
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        let dir_s = dir.to_str().unwrap();
        let err = GitRunner::with_fixed_path_dirs(&clean_home, &[dir_s, "/usr/bin"], |_| {
            FixedGitPathPolicy::StrictSystem
        })
        .unwrap_err();
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        assert!(
            matches!(err, GitError::SecurityViolation(_)),
            "user-owned mode {mode:o} under StrictSystem must fail closed, got: {err:?}"
        );
    }

    // 3. Regular file, dangling symlink, and symlink-to-writable dir in fixed PATH fail closed.
    let not_a_dir = tmp.path().join("plain-file");
    fs::write(&not_a_dir, b"x").unwrap();
    assert!(matches!(
        GitRunner::with_fixed_path_dirs(
            &clean_home,
            &[not_a_dir.to_str().unwrap(), "/usr/bin"],
            |_| FixedGitPathPolicy::StrictSystem,
        ),
        Err(GitError::SecurityViolation(_))
    ));
    let dangling = tmp.path().join("dangling-bin");
    symlink(tmp.path().join("missing-target"), &dangling).unwrap();
    assert!(matches!(
        GitRunner::with_fixed_path_dirs(
            &clean_home,
            &[dangling.to_str().unwrap(), "/usr/bin"],
            |_| FixedGitPathPolicy::StrictSystem,
        ),
        Err(GitError::SecurityViolation(_))
    ));
    let writable_target = tmp.path().join("writable-target");
    fs::create_dir_all(&writable_target).unwrap();
    fs::set_permissions(&writable_target, fs::Permissions::from_mode(0o777)).unwrap();
    let link_to_writable = tmp.path().join("link-to-writable");
    symlink(&writable_target, &link_to_writable).unwrap();
    assert!(matches!(
        GitRunner::with_fixed_path_dirs(
            &clean_home,
            &[link_to_writable.to_str().unwrap(), "/usr/bin"],
            |_| FixedGitPathPolicy::MacOsHomebrewPrefix,
        ),
        Err(GitError::SecurityViolation(_))
    ));

    // 4. Absent optional directory is omitted from `fixed_path` while real host system dirs succeed.
    let runner = GitRunner::with_fixed_path_dirs(
        &clean_home,
        &["/nonexistent-task349-fixed-bin", "/usr/bin"],
        org_platform::confinement::fixed_git_path_policy_for_dir,
    )
    .unwrap();
    assert!(!runner
        .fixed_path()
        .contains("nonexistent-task349-fixed-bin"));
    assert!(runner.fixed_path().contains("/usr/bin"));

    // 5. `derive_sandbox_rules` includes every office fixed git PATH directory in `fixed_write_denies`.
    let rules = derive_sandbox_rules(
        &tmp.path().join("cache.git"),
        ".git",
        &tmp.path().join("wt"),
    );
    for fixed in fixed_git_path_dirs() {
        assert!(
            rules
                .fixed_write_denies
                .iter()
                .any(|p| p == Path::new(fixed)),
            "derive_sandbox_rules must write-deny fixed git PATH dir `{fixed}`"
        );
    }

    // 6. Relative or root `clean_home` fails closed so `GIT_CEILING_DIRECTORIES` is always absolute.
    for bad_home in [
        Path::new("relative-clean-home"),
        Path::new("./relative-clean-home"),
        Path::new("/"),
    ] {
        assert!(
            matches!(GitRunner::new(bad_home), Err(GitError::InvalidInput(_))),
            "expected InvalidInput for non-absolute/root clean_home `{}`",
            bad_home.display()
        );
    }
}
