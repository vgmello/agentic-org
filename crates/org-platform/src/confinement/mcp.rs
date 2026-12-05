//! Process entry for stdio servers. Reopen the active tree without following links
//! at exec time; its owner can replace path components after the office built the plan.
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
#[cfg(target_os = "macos")]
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

fn pinned_dirs(tree: &Path, cwd: &Path) -> io::Result<Option<(File, File, Option<File>)>> {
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
    // Allow read-write access strictly to an existing, non-symlink `.codegraph` index directory
    // beneath the pinned worktree so confined CodeGraph MCP servers can open SQLite WAL/locks
    // while every repository source file remains read-only.
    let codegraph_name = std::ffi::CString::new(".codegraph").expect("static name has no NUL");
    let codegraph = crate::posix::open_at(
        &root,
        &codegraph_name,
        libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_RDONLY,
        0,
    )
    .ok()
    .map(File::from);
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
    Ok(Some((root, dir, codegraph)))
}

fn is_codegraph_server(server: &Path) -> bool {
    server.file_name() == Some(OsStr::new("codegraph"))
}

#[cfg(any(target_os = "linux", test))]
fn apply_codegraph_env_linux(command: &mut Command, server: &Path) {
    if is_codegraph_server(server) {
        // Inside an isolated PID namespace (`--unshare-all`) and private `/tmp`, daemon PID files
        // (`daemon.pid`/`writer.pid`) collide deterministically across sessions (e.g. PID 17) and
        // block subsequent launches. Direct stdio mode avoids the background daemon entirely and
        // cleanly checkpoints WAL / releases `writer.pid` on stdin EOF (`TASK-458`).
        command.args([
            "--setenv",
            "CODEGRAPH_NO_DAEMON",
            "1",
            "--setenv",
            "CODEGRAPH_TELEMETRY",
            "0",
            "--setenv",
            "DO_NOT_TRACK",
            "1",
        ]);
    }
}

#[cfg(any(target_os = "macos", test))]
fn apply_codegraph_env_macos(command: &mut Command, server: &Path) {
    if is_codegraph_server(server) {
        // Seatbelt denies network/socket binds outside `.codegraph`, so direct stdio mode avoids
        // daemon Unix-socket startup failures while enforcing telemetry opt-out (`TASK-458`).
        command
            .env("CODEGRAPH_NO_DAEMON", "1")
            .env("CODEGRAPH_TELEMETRY", "0")
            .env("DO_NOT_TRACK", "1");
    }
}

/// Launch and confine the stdio MCP server.
///
/// On macOS this replaces the helper directly via `exec(2)`. On Linux this stays alive as a
/// single-threaded supervisor for `bwrap --die-with-parent`, avoiding Linux's thread-bound
/// `PR_SET_PDEATHSIG` false kills under multi-threaded runtimes (e.g. Tokio/Codex) while still
/// tearing down the entire PID namespace cleanly on stdin EOF (`POLLHUP`) or parent death so
/// language servers that ignore stdin EOF (e.g. `mcp-language-server`) never leak.
pub fn exec_confined_mcp(args: &[&OsStr]) -> io::Result<i32> {
    let [tree, cwd, server, argv @ ..] = args else {
        return Err(io::Error::other("missing MCP launch arguments"));
    };
    let tree = Path::new(tree);
    let cwd = Path::new(cwd);
    let server = checked_server(Path::new(server))?;
    let pinned = pinned_dirs(tree, cwd)?;
    #[cfg(target_os = "linux")]
    {
        let mut command = bubblewrap_command();
        apply_codegraph_env_linux(&mut command, &server);
        if let Some((dir, _, codegraph)) = &pinned {
            crate::posix::set_close_on_exec(dir, false)?;
            command
                .arg("--ro-bind-fd")
                .arg(dir.as_raw_fd().to_string())
                .arg(tree);
            if let Some(cg) = codegraph {
                crate::posix::set_close_on_exec(cg, false)?;
                command
                    .arg("--bind-fd")
                    .arg(cg.as_raw_fd().to_string())
                    .arg(tree.join(".codegraph"));
            }
        }
        command.arg("--chdir").arg(cwd).arg("--");
        let child = command.arg(server).args(argv).spawn()?;
        // Release the pinned directory fds in the supervisor now that `bwrap` inherited them.
        drop(pinned);
        supervise_linux_child(child)
    }
    #[cfg(target_os = "macos")]
    {
        let has_codegraph = pinned
            .as_ref()
            .is_some_and(|(_, _, codegraph)| codegraph.is_some());
        let mut command = seatbelt_command(tree, has_codegraph);
        apply_codegraph_env_macos(&mut command, &server);
        if let Some((_, dir, _)) = &pinned {
            // SAFETY: this helper is single-threaded and dir owns the validated descriptor.
            if unsafe { libc::fchdir(dir.as_raw_fd()) } != 0 {
                return Err(io::Error::last_os_error());
            }
        } else {
            command.current_dir(cwd);
        }
        Err(command.arg(server).args(argv).exec())
    }
}

#[cfg(target_os = "linux")]
const EOF_GRACE: std::time::Duration = std::time::Duration::from_millis(250);

#[cfg(target_os = "linux")]
fn exit_code_of(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| status.signal().map_or(1, |sig| 128 + sig))
}

#[cfg(target_os = "linux")]
fn fd_is_stream(fd: libc::c_int) -> bool {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::zeroed();
    // SAFETY: `fstat` writes into the valid `MaybeUninit<libc::stat>` buffer for `fd`.
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: `fstat` succeeded, so `stat` is fully initialized.
    let mode = unsafe { stat.assume_init() }.st_mode & libc::S_IFMT;
    mode == libc::S_IFIFO || mode == libc::S_IFSOCK
}

#[cfg(target_os = "linux")]
fn open_pidfd(pid: u32) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    let Ok(pid_t) = libc::pid_t::try_from(pid) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid child pid",
        ));
    };
    // SAFETY: `SYS_pidfd_open` takes `(pid_t, unsigned int)` and returns a new file descriptor
    // (or -1 with errno set) without borrowing pointers.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid_t, 0 as libc::c_uint) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = libc::c_int::try_from(raw)
        .map_err(|_| io::Error::other("pidfd descriptor out of range"))?;
    // SAFETY: `raw >= 0` is a freshly opened, owned file descriptor returned by `pidfd_open`.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

#[cfg(target_os = "linux")]
fn supervise_linux_child(child: std::process::Child) -> io::Result<i32> {
    supervise_linux_child_on_fd(child, libc::STDIN_FILENO)
}

#[cfg(target_os = "linux")]
fn supervise_linux_child_on_fd(
    mut child: std::process::Child,
    stdin_fd: libc::c_int,
) -> io::Result<i32> {
    if !fd_is_stream(stdin_fd) {
        return child.wait().map(exit_code_of);
    }
    match open_pidfd(child.id()) {
        Ok(pidfd) => supervise_with_pidfd(child, pidfd, stdin_fd),
        Err(err) if err.raw_os_error() == Some(libc::ESRCH) => child.wait().map(exit_code_of),
        Err(_) => supervise_fallback(child, stdin_fd),
    }
}

#[cfg(target_os = "linux")]
fn supervise_with_pidfd(
    mut child: std::process::Child,
    pidfd: std::os::fd::OwnedFd,
    stdin_fd: libc::c_int,
) -> io::Result<i32> {
    const HUP_MASK: libc::c_short = libc::POLLHUP | libc::POLLERR | libc::POLLNVAL;
    let mut fds = [
        libc::pollfd {
            fd: pidfd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: stdin_fd,
            events: 0,
            revents: 0,
        },
    ];
    loop {
        fds[0].revents = 0;
        fds[1].revents = 0;
        // SAFETY: `fds` is a valid 2-element `pollfd` array for the duration of the syscall.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        if fds[0].revents != 0 {
            return child.wait().map(exit_code_of);
        }
        if (fds[1].revents & HUP_MASK) != 0 {
            return graceful_then_kill_pidfd(child, &pidfd);
        }
    }
}

#[cfg(target_os = "linux")]
fn graceful_then_kill_pidfd(
    mut child: std::process::Child,
    pidfd: &std::os::fd::OwnedFd,
) -> io::Result<i32> {
    let deadline = std::time::Instant::now() + EOF_GRACE;
    let mut pfd = libc::pollfd {
        fd: pidfd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let timeout_ms = libc::c_int::try_from(remaining.as_millis())
            .unwrap_or(libc::c_int::MAX)
            .max(1);
        pfd.revents = 0;
        // SAFETY: `pfd` points to a valid single `pollfd` for the duration of the syscall.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc > 0 && pfd.revents != 0 {
            return child.wait().map(exit_code_of);
        }
        if rc < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(0)
}

#[cfg(target_os = "linux")]
fn supervise_fallback(mut child: std::process::Child, stdin_fd: libc::c_int) -> io::Result<i32> {
    const HUP_MASK: libc::c_short = libc::POLLHUP | libc::POLLERR | libc::POLLNVAL;
    let mut pfd = libc::pollfd {
        fd: stdin_fd,
        events: 0,
        revents: 0,
    };
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(exit_code_of(status));
        }
        pfd.revents = 0;
        // SAFETY: `pfd` points to a valid single `pollfd` for the duration of the syscall.
        let rc = unsafe { libc::poll(&mut pfd, 1, 50) };
        if rc > 0 && (pfd.revents & HUP_MASK) != 0 {
            let deadline = std::time::Instant::now() + EOF_GRACE;
            while std::time::Instant::now() < deadline {
                if let Some(status) = child.try_wait()? {
                    return Ok(exit_code_of(status));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
            return Ok(0);
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn bubblewrap_command() -> Command {
    let mut child = Command::new("/usr/bin/bwrap");
    // `--die-with-parent` is safe here because `exec_confined_mcp` runs as a dedicated
    // single-threaded supervisor (whose main thread stays alive for the child's full lifetime),
    // insulating `bwrap` from multi-threaded parent runtimes (Tokio/Codex) while guaranteeing
    // atomic PID-namespace teardown if the supervisor is killed.
    child.env_clear().args([
        "--unshare-all",
        "--new-session",
        "--die-with-parent",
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
fn seatbelt_command(tree: &Path, writable_codegraph: bool) -> Command {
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
        if writable_codegraph {
            let mut cg_param = std::ffi::OsString::from("CODEGRAPH_DIR=");
            cg_param.push(tree.join(".codegraph"));
            command.arg("-D").arg(cg_param);
            profile.push_str("(allow file-write* (subpath (param \"CODEGRAPH_DIR\")))");
        }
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
            "--die-with-parent",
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
    fn codegraph_env_applies_direct_mode_and_no_telemetry_only_to_codegraph_server() {
        let mut linux_cg = bubblewrap_command();
        apply_codegraph_env_linux(&mut linux_cg, Path::new("/usr/local/bin/codegraph"));
        let cg_args: Vec<_> = linux_cg.get_args().collect();
        assert!(cg_args
            .windows(3)
            .any(|w| w == ["--setenv", "CODEGRAPH_NO_DAEMON", "1"]));
        assert!(cg_args
            .windows(3)
            .any(|w| w == ["--setenv", "CODEGRAPH_TELEMETRY", "0"]));
        assert!(cg_args
            .windows(3)
            .any(|w| w == ["--setenv", "DO_NOT_TRACK", "1"]));

        let mut linux_other = bubblewrap_command();
        apply_codegraph_env_linux(&mut linux_other, Path::new("/usr/local/bin/other-mcp"));
        assert!(!linux_other
            .get_args()
            .any(|a| a == OsStr::new("CODEGRAPH_NO_DAEMON")));

        let mut mac_cg = seatbelt_command(Path::new("/tasks/a"), true);
        apply_codegraph_env_macos(&mut mac_cg, Path::new("/opt/homebrew/bin/codegraph"));
        let envs: Vec<_> = mac_cg.get_envs().collect();
        assert!(envs.contains(&(OsStr::new("CODEGRAPH_NO_DAEMON"), Some(OsStr::new("1")))));
        assert!(envs.contains(&(OsStr::new("CODEGRAPH_TELEMETRY"), Some(OsStr::new("0")))));
        assert!(envs.contains(&(OsStr::new("DO_NOT_TRACK"), Some(OsStr::new("1")))));

        let mut mac_other = seatbelt_command(Path::new("/tasks/a"), false);
        apply_codegraph_env_macos(&mut mac_other, Path::new("/opt/homebrew/bin/other-mcp"));
        assert!(!mac_other
            .get_envs()
            .any(|(k, _)| k == OsStr::new("CODEGRAPH_NO_DAEMON")));
    }

    #[test]
    fn pinned_dirs_admits_real_codegraph_index_and_ignores_symlink_or_missing() {
        let temp = tempfile::tempdir().unwrap();
        let tree = temp.path().canonicalize().unwrap();
        let outside = tempfile::tempdir().unwrap();

        // Missing `.codegraph` -> None.
        let (_, _, cg) = pinned_dirs(&tree, &tree).unwrap().unwrap();
        assert!(cg.is_none());

        // Symlink `.codegraph` -> ignored (`O_NOFOLLOW`), never followed outside the worktree.
        std::os::unix::fs::symlink(outside.path(), tree.join(".codegraph")).unwrap();
        let (_, _, cg) = pinned_dirs(&tree, &tree).unwrap().unwrap();
        assert!(cg.is_none());
        std::fs::remove_file(tree.join(".codegraph")).unwrap();

        // Regular file `.codegraph` -> ignored (`O_DIRECTORY`).
        std::fs::write(tree.join(".codegraph"), b"not-a-dir").unwrap();
        let (_, _, cg) = pinned_dirs(&tree, &tree).unwrap().unwrap();
        assert!(cg.is_none());
        std::fs::remove_file(tree.join(".codegraph")).unwrap();

        // Real directory `.codegraph` -> pinned descriptor returned.
        std::fs::create_dir(tree.join(".codegraph")).unwrap();
        let (_, _, cg) = pinned_dirs(&tree, &tree).unwrap().unwrap();
        assert!(cg.is_some());
    }

    #[test]
    fn seatbelt_passes_tree_as_data_and_denies_network_by_default() {
        let command = seatbelt_command(Path::new("/tasks/a b"), false);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(command.get_program(), "/usr/bin/sandbox-exec");
        assert_eq!(&args[..3], ["-D", "TREE=/tasks/a b", "-p"]);
        let profile = args[3].to_str().unwrap();
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("(subpath (param \"TREE\"))"));
        assert!(profile.contains("(deny network*)"));
        assert!(profile.contains(r#"(allow file-write* (literal "/dev/null"))"#));
        assert!(!profile.contains("CODEGRAPH_DIR"));
        assert!(!profile.contains("/tasks"));

        let cg_cmd = seatbelt_command(Path::new("/tasks/a b"), true);
        let cg_args: Vec<_> = cg_cmd.get_args().collect();
        assert_eq!(
            &cg_args[..5],
            [
                "-D",
                "TREE=/tasks/a b",
                "-D",
                "CODEGRAPH_DIR=/tasks/a b/.codegraph",
                "-p"
            ]
        );
        let cg_profile = cg_args[5].to_str().unwrap();
        assert!(cg_profile.contains("(allow file-write* (subpath (param \"CODEGRAPH_DIR\")))"));
        assert!(!cg_profile.contains("/tasks"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_supervisor_kills_eof_ignoring_child_on_pipe_close_and_returns_normal_exit() {
        use std::io::Write;
        use std::os::fd::FromRawFd;

        fn make_pipe() -> (std::os::fd::OwnedFd, std::fs::File) {
            let mut fds = [-1 as libc::c_int; 2];
            // SAFETY: `fds` is a valid 2-element array for `pipe2`.
            assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
            // SAFETY: `pipe2` returned two fresh owned descriptors.
            let reader = unsafe { std::os::fd::OwnedFd::from_raw_fd(fds[0]) };
            // SAFETY: `pipe2` returned two fresh owned descriptors.
            let writer = unsafe { std::fs::File::from_raw_fd(fds[1]) };
            (reader, writer)
        }

        // 1. Child that ignores stdin EOF (`sleep 30`) stays alive while writer holds pipe open
        //    (even with unread bytes buffered), then is killed & reaped promptly once writer closes.
        let (reader, mut writer) = make_pipe();
        writer.write_all(b"keep-open").unwrap();
        let child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let closer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(60));
            drop(writer);
        });
        let started = std::time::Instant::now();
        let code = supervise_linux_child_on_fd(child, reader.as_raw_fd()).unwrap();
        closer.join().unwrap();
        let elapsed = started.elapsed();
        assert_eq!(code, 0);
        assert!(
            elapsed >= std::time::Duration::from_millis(50)
                && elapsed < std::time::Duration::from_secs(3),
            "expected EOF teardown shortly after writer close, got {elapsed:?}"
        );

        // 2. Child that exits on its own while writer stays open returns its exit code promptly.
        let (reader2, _writer2) = make_pipe();
        let child2 = Command::new("/bin/false").spawn().unwrap();
        let code2 = supervise_linux_child_on_fd(child2, reader2.as_raw_fd()).unwrap();
        assert_eq!(code2, 1);
    }
}
