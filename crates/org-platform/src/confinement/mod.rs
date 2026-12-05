//! Confinement of the web process.
//!
//! Linux host design section 3.3 (the `confinement` contract of ADR-0017); the macOS
//! requirements are ADR-0008. Narrow OS process-entry confinement: no protocol,
//! storage or domain policy. The web process and the host are the consumers; they
//! keep the wire protocol and decide what a failure means.
//!
//! In the web process: [`disable_core_dumps`], then [`confine_web`]. Call both before
//! runtime/thread creation and before any secret or network input. The host spawn
//! contract closes all inherited descriptors except stdio. We verify that closure
//! rather than closing descriptors owned by safe Rust code.
//!
//! In the host: [`web_confinement_supported`] before any bind, child or secret;
//! [`verify_ready_report`] on the report of the child's ready line; [`verify_web`]
//! after the child's image and peer checks and before any descriptor or secret is
//! sent; [`layers`] for what its log says the child is confined by.
//!
//! # Systems
//!
//! - macOS: the Seatbelt profile of ADR-0008 and the host's `sandbox_check` probes.
//! - GNU/Linux (x86-64 and aarch64): a seccomp filter that kills the process on
//!   every system call outside a fixed list, and under it, where the kernel offers
//!   it, a Landlock domain that allows no path; the host reads the child's
//!   no-new-privileges and seccomp state from `/proc`. The filter must hold: where
//!   the kernel or a container's profile lacks or refuses it, [`confine_web`] and
//!   [`web_confinement_supported`] refuse and name the call and the cause
//!   (ADR-0017 LNX-3). Landlock need not: where the kernel has none, has it turned
//!   off, or a profile refuses its calls, the process is confined by the filter
//!   alone, which holds every guarantee by itself, and [`confine_web`] hands back
//!   why. No setting chooses between the two: the kernel's answers do.
//! - Every other Unix target: each adapter function returns the refusal
//!   ([`crate::Refused`], as an [`io::ErrorKind::Unsupported`] error).
//!
//! [`disable_core_dumps`] is the same call on every system and is not an adapter
//! function. [`fill_entropy`] is the same `getentropy` loop on macOS and GNU/Linux and
//! refuses elsewhere.
//!
//! # Refusals
//!
//! An adapter's own refusal (a precondition that does not hold, a mechanism that is
//! unavailable, a child that is not confined) is an error without an OS error number
//! whose text is `gateway confinement unavailable`. The Linux adapter appends a colon
//! and the cause, and so does the macOS adapter for an entry precondition that does not
//! hold (a thread, or a descriptor other than 0 to 2, which is for whoever started the
//! process to close). A failed connection to the rendezvous keeps its OS error number.

#![deny(unsafe_op_in_unsafe_fn)]

use std::io;
use std::os::unix::net::UnixStream;
use std::path::Path;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as native;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod linux;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use linux as native;

#[cfg_attr(
    any(target_os = "macos", all(target_os = "linux", target_env = "gnu")),
    allow(
        dead_code,
        reason = "refusing fallback module is used on unsupported targets and in unit tests"
    )
)]
mod refused;
#[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
use refused as native;

#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
mod shared;

#[cfg(all(
    test,
    any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))
))]
mod adapter_tests;

#[cfg(any(test, feature = "test-support"))]
pub mod testing;

#[cfg(test)]
mod tests;

/// What the web process reports about the confinement it applied to itself: the
/// evidence of its ready line. The host trusts it as far as it trusts the image it
/// admitted.
///
/// macOS: no Landlock and no seccomp filter (Seatbelt is observed by the host
/// itself, in [`verify_web`]).
///
/// GNU/Linux: `seccomp: true`, and the Landlock ABI where Landlock was applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Enforcement {
    /// The Landlock ABI the process restricted itself under, in full, where it used
    /// Landlock: every right that ABI knows is handled and no rule allows anything.
    /// On a kernel with a newer ABI than the adapter knows, this is the newest one
    /// the adapter knows. `None` where no Landlock domain was applied: an adapter
    /// never reports one that holds only in part.
    pub landlock_abi: Option<u32>,
    /// Whether the process installed its seccomp filter. Where it did, a forbidden
    /// system call kills the process; it never returns an error. The ready line has
    /// no field for this: the host observes the filter on the process itself, and
    /// the Linux [`verify_ready_report`] and [`verify_web`] do not read this field.
    pub seccomp: bool,
}

/// What [`confine_web`] hands a process that has confined itself.
#[derive(Debug)]
pub struct Confined {
    /// The connection to the launch rendezvous.
    pub stream: UnixStream,
    /// What the process may report in its ready line.
    pub enforcement: Enforcement,
    /// GNU/Linux: why no Landlock domain was applied, when none was (the call that
    /// failed and its error, or that the kernel has no Landlock). The process is
    /// then confined by the seccomp filter alone, and tells its host this reason.
    /// It is the adapter's own text: call names, error names and small numbers,
    /// never a path or anything the process was sent. `None` where Landlock was
    /// applied, and on every system whose adapter has no Landlock.
    pub landlock_not_applied: Option<String>,
}

/// What a web process is confined by, in words for the host's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layers {
    /// macOS: `the Seatbelt profile`. GNU/Linux: `the seccomp filter and Landlock
    /// ABI <n>`, or `the seccomp filter alone`.
    pub description: String,
    /// Whether the adapter has a Landlock layer and the process reports none: it
    /// then knows why ([`Confined::landlock_not_applied`]), and the host should have
    /// its reason. Always false on a system whose adapter has no Landlock.
    pub landlock_missing: bool,
}

/// The fixed text of this module's own refusals. An adapter that can say more
/// appends a colon and the cause.
const REFUSAL: &str = "gateway confinement unavailable";

fn refused() -> io::Error {
    io::Error::other(REFUSAL)
}

/// Disable core dumps before loading any potentially sensitive process state.
pub fn disable_core_dumps() -> io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: a valid initialized input, no descriptors or memory retained by libc.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) } != 0 {
        return Err(refused());
    }
    Ok(())
}

/// Confine this process, the web process, and return its connection to the launch
/// rendezvous together with what it may report in its ready line. The stream is
/// returned only after confinement is in force, so it cannot be used unconfined.
///
/// macOS: apply the reviewed policy, only with verified main/never-threaded entry
/// and exactly the host's three stdio descriptors, then connect to `rendezvous`,
/// the one connection the policy allows. Failure must terminate the caller before
/// readiness. Unsupported platforms never return success.
///
/// GNU/Linux, in this order: limit the C library's allocator to one arena; disable
/// core dumps and same-user tracing; require exactly one thread now (a thread that
/// has ended does not count) and exactly descriptors 0 to 2; connect to
/// `rendezvous`, an absolute path, the last socket the process creates; set
/// no-new-privileges; restrict the process with Landlock where the kernel offers it
/// (at the kernel's ABI, from 1 up: every right of the ABI handled, no rule);
/// install the seccomp filter. Landlock is never a reason to fail: if its version
/// query, `landlock_create_ruleset` or `landlock_restrict_self` fails for any
/// reason, the process goes on without it and
/// [`landlock_not_applied`](Confined::landlock_not_applied) says why. Any other
/// failure returns an error that names the call and the cause, and the connected
/// stream is dropped: the caller never holds a stream unconfined. After a failed
/// installation of the filter the process is partly confined and must still exit.
/// After it returns, opening a file, creating, connecting or binding a socket and
/// starting a program each kill the process, with or without Landlock: the filter
/// alone stops them. The host therefore starts the web process without
/// `RUST_BACKTRACE`: a backtrace opens files.
///
/// What the caller must not do once confined on GNU/Linux, because the filter's
/// list lacks the call and the process would be killed, not refused:
///
/// - anything that opens a file: `std::fs`, a backtrace,
///   `std::thread::available_parallelism` (it reads `/proc/self/cgroup` and the
///   control group's files), the local time zone (`localtime`), name resolution,
///   loading a library;
/// - `std::thread::sleep` (`clock_nanosleep`); a runtime's timers and a channel's
///   timed wait are `epoll_wait` and `futex`, which are on the list;
/// - asking who it is: `geteuid`, `getuid` and the like;
/// - a new socket, `connect`, `bind`, `listen`, a send that names a destination or
///   carries a flag other than `MSG_DONTWAIT` and `MSG_NOSIGNAL`, and `sendmsg`: it
///   can receive descriptors, not send them;
/// - a new process, a signal to another process, executable memory.
///
/// It may start threads, allocate and grow memory, read the fixed clocks, get random
/// bytes, and read, write, poll, accept on and shut down the descriptors it holds
/// and receives.
///
/// The allocator limit is there because glibc opens
/// `/proc/sys/vm/overcommit_memory` the first time the heap of an arena other than
/// the main one shrinks, and the filter kills that open. If the limit cannot be set,
/// the call refuses before it has changed anything. The limit holds only when this
/// is called before the process ever had a second thread: an earlier thread, even
/// one that was joined, may have left a second arena, and then a later thread's
/// allocator can make that open and the process is killed. That is the filter
/// failing closed, never an unconfined process. The cost is one allocator lock for
/// all threads; each thread keeps its own cache of small blocks.
pub fn confine_web(rendezvous: &Path) -> io::Result<Confined> {
    native::confine_web(rendezvous)
}

/// Whether this platform has a web process confinement adapter. The host asks before
/// any bind, child or secret handoff. macOS: supported. Every other target refuses
/// with the reason until its adapter exists (ADR-0017 LNX-3/LNX-5).
///
/// GNU/Linux: answered from what the asking process can observe without confining
/// itself, and only what the seccomp filter needs: the architecture has a system
/// call list, the kernel can kill a process from a filter
/// (`SECCOMP_GET_ACTION_AVAIL`), and it lets this process install a filter on all
/// its threads (the installing call with no filter, which a kernel that would take
/// one answers with `EFAULT`). Landlock is not asked. A refusal is this module's
/// own, with the reason: which call failed with which error. The web process can
/// still fail to install its filter afterwards, for example for lack of memory;
/// then it exits before it reports ready.
///
/// A target without an adapter answers [`crate::Refused`], as an
/// [`io::ErrorKind::Unsupported`] error.
pub fn web_confinement_supported() -> io::Result<()> {
    native::supported()
}

/// Checks the confinement report of the web process's ready line. macOS has no
/// Landlock and no seccomp, so a report of either refuses. Every other target
/// refuses until its adapter checks its own report.
///
/// GNU/Linux: accepts a report without Landlock (the process is confined by its
/// filter alone) and one with a Landlock ABI of 1 or higher. The `seccomp` field is
/// not read: the ready line cannot carry it, and [`verify_web`] observes the filter.
pub fn verify_ready_report(enforcement: &Enforcement) -> io::Result<()> {
    native::verify_ready_report(enforcement)
}

/// Parent-only kernel observation after child image/peer verification: the report
/// is checked as in [`verify_ready_report`], then the child's confinement itself.
/// macOS queries permissions for the critical paths without opening or reading
/// those paths.
///
/// GNU/Linux reads `/proc/<pid>/status` once and requires `NoNewPrivs: 1`,
/// `Seccomp: 2` and more seccomp filters than the calling process has itself: a
/// child inherits its parent's filters, as under a container's profile, so only one
/// more is the web process's own. A missing or unreadable entry refuses. It cannot
/// observe another process's Landlock domain, so `critical` is not used and the
/// Landlock state is the report's alone: the host trusts it as far as it trusts the
/// image it admitted. It cannot tell which filter the process installed either.
///
/// It takes a process id, and a process id alone can be reused: once a child has
/// been reaped, another process may get its number. The caller must therefore hold
/// the child, unreaped, across this call, and check through its own child handle
/// after the call that the child has not exited. Only then was the status read that
/// of the admitted child.
pub fn verify_web(pid: u32, enforcement: &Enforcement, critical: &[&Path]) -> io::Result<()> {
    native::verify_web(pid, enforcement, critical)
}

/// What a web process with this report is confined by, for the host's log. It
/// observes nothing: call it for a child that [`verify_web`] has accepted with the
/// same report. A report the adapter does not accept refuses here too, and a target
/// without an adapter refuses.
pub fn layers(enforcement: &Enforcement) -> io::Result<Layers> {
    native::layers(enforcement)
}

/// OS CSPRNG without opening an ambient random-device path after confinement.
/// Each call uses the OS's bounded getentropy operation; there is no file fallback.
/// macOS and GNU/Linux: `getentropy`. Every other target refuses.
pub fn fill_entropy(bytes: &mut [u8]) -> io::Result<()> {
    native::fill_entropy(bytes)
}

/// Whether this target's sandbox mechanism can filter outbound `AF_UNIX` connections by socket
/// path (macOS Seatbelt can; Linux seccomp filters `socket(AF_UNIX)` at syscall entry without
/// inspecting `connect()` paths). Unknown targets return `true` (fail closed).
pub fn unix_socket_path_filter_supported() -> bool {
    native::unix_socket_path_filter_supported()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod mcp;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use mcp::exec_confined_mcp;

mod git_path;
pub use git_path::{
    fixed_git_path_dirs, fixed_git_path_policy_for_dir, path_overlaps_fixed_git_dirs,
    validate_fixed_git_executable, validate_fixed_git_path_dir, FixedGitPathPolicy,
    LINUX_FIXED_GIT_PATH_DIRS, MACOS_FIXED_GIT_PATH_DIRS,
};

mod runtime_bwrap;
pub use runtime_bwrap::{
    build_runtime_bwrap_args, outer_sandbox_available, outer_sandbox_supported, wrap_outer_sandbox,
    OuterSandboxConfig, RUNTIME_BWRAP_BIN,
};

#[cfg(any(test, target_os = "linux"))]
const LINUX_MCP_ROOTS: &[&str] = &["/usr", "/lib", "/lib64", "/bin"];

#[cfg(any(test, target_os = "macos"))]
const MACOS_MCP_ROOTS: &[&str] = &[
    "/usr",
    "/bin",
    "/System/Library",
    "/System/Cryptexes",
    "/opt/homebrew",
];

/// Host tool directories made visible by the native stdio MCP wrapper.
pub fn mcp_tool_roots() -> &'static [&'static str] {
    #[cfg(target_os = "linux")]
    return LINUX_MCP_ROOTS;
    #[cfg(target_os = "macos")]
    return MACOS_MCP_ROOTS;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return &[];
}

/// Whether the native stdio MCP isolation mechanism is bubblewrap.
pub fn mcp_uses_bubblewrap() -> bool {
    cfg!(target_os = "linux")
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn exec_confined_mcp(_: &[&std::ffi::OsStr]) -> io::Result<i32> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "MCP confinement unavailable",
    ))
}

/// Whether the local OS has a supported MCP wrapper installed. A denied namespace
/// operation still fails closed at process startup.
pub fn mcp_wrapper_available() -> bool {
    (cfg!(target_os = "linux") && Path::new("/usr/bin/bwrap").is_file())
        || (cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").is_file())
}
