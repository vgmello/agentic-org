//! Process entry for stdio servers. Reopen the active tree without following links
//! at exec time; its owner can replace path components after the office built the plan.
use std::ffi::OsStr;
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// Replace this single-threaded helper with bubblewrap; every failure exits before
/// running the configured binary.
#[cfg(target_os = "linux")]
pub fn exec_confined_mcp(args: &[&OsStr]) -> io::Result<()> {
    let [tree, cwd, server, argv @ ..] = args else {
        return Err(io::Error::other("missing MCP launch arguments"));
    };
    let mut child = bubblewrap_command();
    let tree = Path::new(tree);
    let pinned = if tree.as_os_str().is_empty() {
        None
    } else {
        let relative = tree.strip_prefix("/").map_err(io::Error::other)?;
        let dir = crate::fs::open_directory_beneath(Path::new("/"), relative)?;
        let fd = dir.as_raw_fd();
        // SAFETY: fd is held by dir across exec, and this entry point is called
        // before any worker threads start. bwrap consumes the mount descriptor.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        child.arg("--ro-bind-fd").arg(fd.to_string()).arg(tree);
        Some(dir)
    };
    let error = child
        .arg("--chdir")
        .arg(cwd)
        .arg("--")
        .arg(server)
        .args(argv)
        .exec();
    drop(pinned);
    Err(error)
}

#[cfg(any(target_os = "linux", test))]
fn bubblewrap_command() -> Command {
    let mut child = Command::new("/usr/bin/bwrap");
    child.env_clear().args([
        "--unshare-all",
        "--die-with-parent",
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
    let mut profile = String::from("(version 1)(deny default)(allow process-fork)(allow process-exec)(allow sysctl-read)(allow file-read* (literal \"/dev/null\") (literal \"/dev/urandom\"))");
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

#[cfg(target_os = "macos")]
pub fn exec_confined_mcp(args: &[&OsStr]) -> io::Result<()> {
    let [tree, cwd, server, argv @ ..] = args else {
        return Err(io::Error::other("missing MCP launch arguments"));
    };
    let tree = Path::new(tree);
    if !tree.as_os_str().is_empty() && tree.canonicalize()? != tree {
        return Err(io::Error::other("MCP worktree must be canonical"));
    }
    Err(seatbelt_command(tree)
        .current_dir(cwd)
        .arg(server)
        .args(argv)
        .exec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubblewrap_isolates_namespaces_and_mounts_only_readonly_toolchains() {
        let command = bubblewrap_command();
        assert_eq!(command.get_program(), "/usr/bin/bwrap");
        let mut expected = vec![
            "--unshare-all",
            "--die-with-parent",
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
        assert!(!profile.contains("network"));
        assert!(!profile.contains("file-write"));
        assert!(!profile.contains("/tasks"));
    }
}
