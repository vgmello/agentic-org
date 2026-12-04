//! Process entry for stdio servers. Reopen the active tree without following links
//! at exec time; its owner can replace path components after the office built the plan.
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Component;
use std::path::Path;
use std::process::Command;

/// Validate both the spelling and destination before passing the server to a native wrapper.
fn checked_server(server: &Path) -> io::Result<std::path::PathBuf> {
    let visible = |p: &Path| {
        super::mcp_tool_roots()
            .iter()
            .any(|root| p.starts_with(root))
    };
    if !visible(server) || server.components().any(|part| part == Component::ParentDir) {
        return Err(io::Error::other("invalid MCP executable path"));
    }
    let canonical = server.canonicalize()?;
    if !visible(&canonical) {
        return Err(io::Error::other(
            "MCP executable resolves outside tool directories",
        ));
    }
    Ok(canonical)
}

fn pinned_dirs(tree: &Path, cwd: &Path) -> io::Result<Option<(File, File)>> {
    if tree.as_os_str().is_empty() {
        if cwd == Path::new("/") || (cfg!(target_os = "linux") && cwd == Path::new("/tmp")) {
            return Ok(None);
        }
        return Err(io::Error::other(
            "invalid MCP working directory without worktree",
        ));
    }
    let relative = tree.strip_prefix("/").map_err(io::Error::other)?;
    if relative.as_os_str().is_empty() {
        return Err(io::Error::other("host root cannot be an MCP worktree"));
    }
    let root = crate::fs::open_directory_beneath(Path::new("/"), relative)?;
    let mut dir = root.try_clone()?;
    for part in cwd
        .strip_prefix(tree)
        .map_err(io::Error::other)?
        .components()
    {
        let Component::Normal(name) = part else {
            return Err(io::Error::other("invalid MCP working directory"));
        };
        let name = std::ffi::CString::new(name.as_encoded_bytes())?;
        dir = crate::posix::open_at(
            &dir,
            &name,
            libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_RDONLY,
            0,
        )?
        .into();
    }
    Ok(Some((root, dir)))
}

/// Replace the single-threaded helper with the native confined process.
pub fn exec_confined_mcp(args: &[&OsStr]) -> io::Result<()> {
    let [tree, cwd, server, argv @ ..] = args else {
        return Err(io::Error::other("missing MCP launch arguments"));
    };
    let tree = Path::new(tree);
    let cwd = Path::new(cwd);
    let server = checked_server(Path::new(server))?;
    let pinned = pinned_dirs(tree, cwd)?;
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = bubblewrap_command();
        if let Some((dir, _)) = &pinned {
            crate::posix::set_close_on_exec(dir, false)?;
            command
                .arg("--ro-bind-fd")
                .arg(dir.as_raw_fd().to_string())
                .arg(tree);
        }
        command.arg("--chdir").arg(cwd).arg("--");
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = seatbelt_command(tree);
        if let Some((_, dir)) = &pinned {
            // SAFETY: this helper is single-threaded and dir owns the validated descriptor.
            if unsafe { libc::fchdir(dir.as_raw_fd()) } != 0 {
                return Err(io::Error::last_os_error());
            }
        } else {
            command.current_dir(cwd);
        }
        command
    };
    Err(command.arg(server).args(argv).exec())
}

#[cfg(any(target_os = "linux", test))]
fn bubblewrap_command() -> Command {
    let mut child = Command::new("/usr/bin/bwrap");
    // Do not pass `--die-with-parent`: on Linux it sets `PR_SET_PDEATHSIG(SIGKILL)`,
    // which fires when the spawning OS thread exits rather than the parent process.
    // Multi-threaded runtimes (e.g. Tokio/Codex) spawn MCP children from pooled threads
    // whose idle teardown kills live confined MCP servers mid-session. Stdio EOF plus
    // `--unshare-all` (PID namespace) handles child teardown when the runtime exits.
    child.env_clear().args([
        "--unshare-all",
        "--new-session",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--setenv",
        "TMPDIR",
        "/tmp",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "PATH",
        "/usr/local/bin:/usr/bin:/bin",
    ]);
    for &dir in super::LINUX_MCP_ROOTS {
        if Path::new(dir).exists() {
            child.args(["--ro-bind", dir, dir]);
        }
    }
    child
}

#[cfg(any(target_os = "macos", test))]
fn seatbelt_command(tree: &Path) -> Command {
    // Parameter substitution keeps repository paths out of Seatbelt source.
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin");
    let mut profile = String::from("(version 1)(deny default)(import \"system.sb\")(deny network*)(allow process-fork)(allow process-exec)(allow file-read* (literal \"/dev/null\") (literal \"/dev/urandom\") (literal \"/dev/random\"))(allow file-write* (literal \"/dev/null\"))");
    for root in super::MACOS_MCP_ROOTS {
        use std::fmt::Write;
        write!(profile, "(allow file-read* (subpath \"{root}\"))").expect("write to string");
    }
    if !tree.as_os_str().is_empty() {
        let mut parameter = std::ffi::OsString::from("TREE=");
        parameter.push(tree);
        command.arg("-D").arg(parameter);
        profile.push_str("(allow file-read* (subpath (param \"TREE\")))");
    }
    command.arg("-p").arg(profile);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_rejects_untrusted_paths_before_exec() {
        let temp = tempfile::tempdir().unwrap();
        let tree = temp.path().canonicalize().unwrap();
        let real = tree.join("real");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, tree.join("link")).unwrap();
        assert!(pinned_dirs(&tree, &real).unwrap().is_some());
        assert!(pinned_dirs(&tree, &tree.join("link")).is_err());
        assert!(pinned_dirs(Path::new("/"), &real).is_err());
        assert!(pinned_dirs(Path::new(""), &real).is_err());
        assert!(pinned_dirs(&tree, Path::new("/")).is_err());
        assert!(checked_server(Path::new("-f")).is_err());
        assert!(checked_server(&real).is_err());
    }

    #[test]
    fn bubblewrap_isolates_namespaces_and_mounts_only_readonly_toolchains() {
        let command = bubblewrap_command();
        assert_eq!(command.get_program(), "/usr/bin/bwrap");
        let mut expected = vec![
            "--unshare-all",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--clearenv",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "PATH",
            "/usr/local/bin:/usr/bin:/bin",
        ];
        for dir in ["/usr", "/lib", "/lib64", "/bin"] {
            if Path::new(dir).exists() {
                expected.extend(["--ro-bind", dir, dir]);
            }
        }
        assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn seatbelt_passes_tree_as_data_and_denies_network_by_default() {
        let command = seatbelt_command(Path::new("/tasks/a b"));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(command.get_program(), "/usr/bin/sandbox-exec");
        assert_eq!(&args[..3], ["-D", "TREE=/tasks/a b", "-p"]);
        let profile = args[3].to_str().unwrap();
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("(subpath (param \"TREE\"))"));
        assert!(profile.contains("(deny network*)"));
        assert!(profile.contains(r#"(allow file-write* (literal "/dev/null"))"#));
        assert!(!profile.contains("/tasks"));
    }
}
