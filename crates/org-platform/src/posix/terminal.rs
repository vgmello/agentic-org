//! Terminal settings (`tcgetattr`, `tcsetattr`), pseudo-terminals (`openpty`), and local calendar time.

use std::io;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::Command;

use super::check;

/// The settings of the terminal `fd` (`tcgetattr`).
pub fn terminal_attributes(fd: impl AsFd) -> io::Result<libc::termios> {
    // SAFETY: termios is plain data for which all-zero bytes are a valid value.
    let mut settings: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is borrowed from its owner; `settings` is a live, exclusively borrowed
    // termios that tcgetattr writes.
    check(unsafe { libc::tcgetattr(fd.as_fd().as_raw_fd(), &mut settings) })?;
    Ok(settings)
}

/// Apply `settings` to the terminal `fd` now (`tcsetattr` with `TCSANOW`).
pub fn set_terminal_attributes(fd: impl AsFd, settings: &libc::termios) -> io::Result<()> {
    // SAFETY: `fd` is borrowed from its owner; `settings` is an initialized termios that
    // tcsetattr only reads.
    check(unsafe { libc::tcsetattr(fd.as_fd().as_raw_fd(), libc::TCSANOW, settings) }).map(drop)
}

/// Disable terminal echo (`ECHO`) on `fd` so pasted secrets are not reflected back into output.
pub fn disable_terminal_echo(fd: impl AsFd) -> io::Result<()> {
    let mut settings = terminal_attributes(&fd)?;
    settings.c_lflag &= !libc::ECHO;
    set_terminal_attributes(&fd, &settings)
}

/// A new pseudo-terminal (`openpty`): its controlling side and its terminal side, both
/// close-on-exec, so only a child given one of them explicitly inherits it.
pub fn open_pseudo_terminal() -> io::Result<(OwnedFd, OwnedFd)> {
    let (mut controller, mut terminal) = (-1, -1);
    // SAFETY: openpty writes the two live, exclusively borrowed ints; no name, settings or
    // window size is asked for or given.
    let opened = unsafe {
        libc::openpty(
            &mut controller,
            &mut terminal,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if opened != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful openpty returns two new descriptors that nothing else owns.
    let (controller, terminal) = unsafe {
        (
            OwnedFd::from_raw_fd(controller),
            OwnedFd::from_raw_fd(terminal),
        )
    };
    for side in [&controller, &terminal] {
        super::set_close_on_exec(side, true)?;
    }
    Ok((controller, terminal))
}

/// Start `command` in a new session whose controlling terminal is the terminal on its
/// standard input (`setsid`, then `TIOCSCTTY`), as a person's shell would. Give it a
/// terminal side of [`open_pseudo_terminal`] as its standard input.
pub fn with_controlling_terminal(command: &mut Command) -> &mut Command {
    // SAFETY: the closure runs in the child between fork and exec and calls only setsid
    // and ioctl, which are async-signal-safe, and reads errno; it touches no state of the
    // parent.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    }
}

/// The local calendar time of `seconds` since the Unix epoch (`localtime_r`), or `None`
/// when the system cannot represent it.
pub fn local_time(seconds: libc::time_t) -> Option<libc::tm> {
    // SAFETY: tm is plain data for which all-zero bytes are a valid value.
    let mut broken_down: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `seconds` is a live time_t it reads and `broken_down` a live, exclusively
    // borrowed tm it writes; the reentrant variant keeps no static state.
    let result = unsafe { libc::localtime_r(&seconds, &mut broken_down) };
    (!result.is_null()).then_some(broken_down)
}
