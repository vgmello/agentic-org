//! Owner-only local Unix stream listeners and connections with peer-UID verification and
//! `SCM_RIGHTS` descriptor transfer.
//!
//! Keeps raw `std::os::unix::net` plumbing inside `org-socket` so higher-level portable crates
//! (such as `org-local-ingress`) depend only on this boundary.

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::{effective_uid, peer_allowed, poll_readable, rights};

/// Failure to receive descriptors over a [`LocalStream`].
#[derive(Debug)]
pub enum RecvFdsError {
    /// The deadline passed before the expected descriptor message arrived.
    TimedOut,
    /// Fatal `SCM_RIGHTS` receive failure (see [`rights::ReceiveError::Fatal`]).
    Fatal(io::Error),
    /// Non-fatal I/O setup or polling error.
    Io(io::Error),
}

impl fmt::Display for RecvFdsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TimedOut => f.write_str("timed out waiting for descriptors"),
            Self::Fatal(err) => write!(f, "fatal descriptor receive: {err}"),
            Self::Io(err) => write!(f, "descriptor receive failed: {err}"),
        }
    }
}

impl std::error::Error for RecvFdsError {}

/// An owner-only Unix stream listener bound inside a verified `0700` directory with `0600`
/// socket permissions.
pub struct LocalListener {
    listener: UnixListener,
    path: PathBuf,
    inode: Option<(u64, u64)>,
}

impl LocalListener {
    /// Binds a local Unix stream listener at `path`.
    ///
    /// Creates and verifies the parent directory as `0700` owned by the effective user, refuses
    /// symlinks or non-socket entries at `path`, refuses to unlink a socket that already has an
    /// active listener, removes stale dead sockets, binds `path` with mode `0600`, and places
    /// the listener in nonblocking mode.
    pub fn bind(path: &Path) -> io::Result<Self> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "socket path must have a parent",
            )
        })?;
        let uid = effective_uid();
        org_platform::fs::create_owner_only_dir_all(parent)?;
        org_platform::fs::verify_owner_only_dir(parent, uid)?;

        match fs::symlink_metadata(path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.file_type().is_socket() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "refusing to replace non-socket entry at socket path",
                    ));
                }
                if meta.uid() != uid {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "existing socket belongs to another user",
                    ));
                }
                match UnixStream::connect(path) {
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::AddrInUse,
                            "socket path already has an active listener",
                        ));
                    }
                    Err(err)
                        if matches!(
                            err.kind(),
                            io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                        ) =>
                    {
                        fs::remove_file(path)?;
                    }
                    Err(err) => return Err(err),
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }

        // Bind to a unique sibling temporary name, tighten permissions to 0600, then rename
        // atomically onto `path` so no observer can ever see the socket with default umask mode
        // (e.g. 0755 on macOS) between `bind` and `chmod`.
        static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_path = parent.join(format!(".local-bind-{}-{seq}.tmp", std::process::id()));
        let _ = fs::remove_file(&tmp_path);
        let listener = UnixListener::bind(&tmp_path)?;
        if let Err(err) = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))
            .and_then(|()| fs::rename(&tmp_path, path))
        {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        listener.set_nonblocking(true)?;
        let inode = fs::symlink_metadata(path)
            .ok()
            .map(|meta| (meta.dev(), meta.ino()));
        Ok(Self {
            listener,
            path: path.to_path_buf(),
            inode,
        })
    }

    /// Returns the filesystem path of the bound socket.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Clones the underlying listening socket descriptor so a host supervisor can hand it to a
    /// confined child via `SCM_RIGHTS` while [`LocalListener`] retains ownership of unlinking the
    /// path on drop.
    pub fn try_clone_raw(&self) -> io::Result<OwnedFd> {
        Ok(self.listener.try_clone()?.into())
    }

    /// Accepts the next connection whose kernel peer UID equals `expected_uid`.
    ///
    /// Peers with any other UID are closed immediately and ignored. Polls at `poll_interval`
    /// and returns `Ok(None)` once `stop()` returns `true`.
    pub fn accept_same_uid(
        &self,
        expected_uid: u32,
        poll_interval: Duration,
        mut stop: impl FnMut() -> bool,
    ) -> io::Result<Option<LocalStream>> {
        let interval = poll_interval.max(Duration::from_millis(5));
        loop {
            if stop() {
                return Ok(None);
            }
            match poll_readable(self.listener.as_raw_fd(), interval) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if !peer_allowed(&stream, expected_uid) {
                        drop(stream);
                        continue;
                    }
                    stream.set_nonblocking(true)?;
                    return Ok(Some(LocalStream { stream }));
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
    }
}

impl Drop for LocalListener {
    fn drop(&mut self) {
        let should_remove = match (self.inode, fs::symlink_metadata(&self.path)) {
            (Some((dev, ino)), Ok(meta)) => {
                meta.file_type().is_socket() && meta.dev() == dev && meta.ino() == ino
            }
            _ => false,
        };
        if should_remove {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A peer-UID-verified local Unix stream capable of passing and receiving descriptors.
pub struct LocalStream {
    stream: UnixStream,
}

impl LocalStream {
    /// Connects to an owner-only Unix stream at `path` and verifies that the parent directory is
    /// `0700` owned by `expected_uid`, `path` is a real socket (never a symlink) owned by
    /// `expected_uid`, and the connected kernel peer UID equals `expected_uid`.
    pub fn connect_same_uid(path: &Path, expected_uid: u32) -> io::Result<Self> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "socket path must have a parent",
            )
        })?;
        org_platform::fs::verify_owner_only_dir(parent, expected_uid)?;
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_socket() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bridge path is not a Unix socket",
            ));
        }
        if meta.uid() != expected_uid || (meta.mode() & 0o7777) != 0o600 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bridge socket ownership or permissions are unsafe",
            ));
        }
        let stream = UnixStream::connect(path)?;
        if !peer_allowed(&stream, expected_uid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bridge peer UID does not match expected user",
            ));
        }
        stream.set_nonblocking(true)?;
        Ok(Self { stream })
    }

    /// Sends a one-byte `marker` with `descriptors` via `SCM_RIGHTS` before `deadline`.
    pub fn send_fds(
        &self,
        marker: u8,
        descriptors: &[BorrowedFd<'_>],
        deadline: Instant,
    ) -> Result<(), rights::SendError> {
        rights::send(self.stream.as_fd(), &[marker], descriptors, deadline)
    }

    /// Receives a one-byte `marker` and exactly `expected` descriptors before `deadline`.
    ///
    /// Keeps the underlying control stream open after returning so the caller can hold it as a
    /// liveness lease until it drops.
    pub fn recv_fds(
        &mut self,
        expected: usize,
        marker: u8,
        deadline: Instant,
        fence: &Mutex<()>,
    ) -> Result<Vec<OwnedFd>, RecvFdsError> {
        let cloned = self.stream.try_clone().map_err(RecvFdsError::Io)?;
        cloned.set_nonblocking(true).map_err(RecvFdsError::Io)?;
        let mut receiver = rights::StreamReceiver::new(cloned);
        loop {
            match receiver.receive_marker(expected, marker, fence) {
                Ok(fds) => return Ok(fds),
                Err(rights::ReceiveError::WouldBlock) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(RecvFdsError::TimedOut);
                    }
                    let Some(fd) = receiver.fd() else {
                        return Err(RecvFdsError::TimedOut);
                    };
                    match poll_readable(fd.as_raw_fd(), left.min(Duration::from_millis(50))) {
                        Ok(_) => {}
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                        Err(err) => return Err(RecvFdsError::Io(err)),
                    }
                }
                Err(rights::ReceiveError::Fatal(err)) => return Err(RecvFdsError::Fatal(err)),
            }
        }
    }

    /// Waits until the peer closes the connection (or sends unexpected data) or `stop()` becomes
    /// `true`, without busy-looping.
    pub fn wait_closed(&mut self, poll_interval: Duration, mut stop: impl FnMut() -> bool) {
        let interval = poll_interval.max(Duration::from_millis(5));
        let mut buf = [0u8; 16];
        loop {
            if stop() {
                return;
            }
            match poll_readable(self.stream.as_raw_fd(), interval) {
                Ok(false) => continue,
                Ok(true) => match self.stream.read(&mut buf) {
                    Ok(0) => return,
                    Ok(_) => return,
                    Err(err)
                        if matches!(
                            err.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) =>
                    {
                        continue;
                    }
                    Err(_) => return,
                },
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            }
        }
    }
}

/// Connects asynchronously to an owner-only Unix stream at `path`, verifying `0700` parent
/// ownership, `0600` non-symlink socket permissions, and kernel peer UID before wrapping the
/// nonblocking descriptor in `tokio::net::UnixStream` (`ADR-0047`).
#[cfg(feature = "tokio")]
pub fn connect_same_uid_async(
    path: &Path,
    expected_uid: u32,
) -> io::Result<tokio::net::UnixStream> {
    let local = LocalStream::connect_same_uid(path, expected_uid)?;
    tokio::net::UnixStream::from_std(local.stream)
}

impl LocalStream {
    /// Converts this verified local stream into a Tokio async `UnixStream`.
    #[cfg(feature = "tokio")]
    pub fn into_tokio(self) -> io::Result<tokio::net::UnixStream> {
        self.stream.set_nonblocking(true)?;
        tokio::net::UnixStream::from_std(self.stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn binds_owner_only_transfers_tcp_listener_and_waits_for_close() {
        let dir =
            std::env::temp_dir().join(format!("org-socket-local-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sock_path = dir.join("bridge.sock");
        let listener = LocalListener::bind(&sock_path).unwrap();
        let meta = fs::symlink_metadata(&sock_path).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);

        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let expected_port = tcp.local_addr().unwrap().port();
        let uid = effective_uid();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_server = Arc::clone(&stop);

        let server = thread::spawn(move || {
            let mut conn = listener
                .accept_same_uid(uid, Duration::from_millis(10), || {
                    stop_server.load(Ordering::Relaxed)
                })
                .unwrap()
                .expect("client connection");
            conn.send_fds(
                0xA5,
                &[tcp.as_fd()],
                Instant::now() + Duration::from_secs(2),
            )
            .unwrap();
            conn.wait_closed(Duration::from_millis(10), || {
                stop_server.load(Ordering::Relaxed)
            });
        });

        let mut client = LocalStream::connect_same_uid(&sock_path, uid).unwrap();
        let fence = Mutex::new(());
        let fds = client
            .recv_fds(1, 0xA5, Instant::now() + Duration::from_secs(2), &fence)
            .unwrap();
        assert_eq!(fds.len(), 1);
        let received = rights::tcp_listener(fds.into_iter().next().unwrap()).unwrap();
        assert_eq!(received.local_addr().unwrap().port(), expected_port);
        drop(client);

        server.join().unwrap();
        assert!(!sock_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_symlink_at_socket_path() {
        let dir = std::env::temp_dir().join(format!("org-socket-local-sym-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        org_platform::fs::create_owner_only_dir_all(&dir).unwrap();
        let link = dir.join("bridge.sock");
        org_platform::fs::create_symlink(Path::new("/tmp/nope"), &link).unwrap();
        let err = LocalListener::bind(&link).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        let _ = fs::remove_dir_all(&dir);
    }
}
