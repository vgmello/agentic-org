//! User-UID-verified `SCM_RIGHTS` descriptor bridge between the PID 1-activated long-lived
//! unprivileged FD holder (`agentic-org domain _fd-holder`) and `org-host` (ADR-0046).
//!
//! **Spawn-storm invariant:** [`run_fd_holder`] NEVER exits after sending the `:443` and `:80`
//! listeners. It holds the control connection open while `org-host` runs and loops back to accept
//! the next connection whenever `org-host` restarts.

use std::io;
use std::net::TcpListener;
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use org_socket::local::{LocalListener, LocalStream, RecvFdsError};
use org_socket::{effective_uid, rights};

const BRIDGE_MARKER: u8 = b'L';
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// Active lease on the privileged `:443` and `:80` listeners obtained from the FD holder.
///
/// Dropping this lease closes the control stream, letting the FD holder immediately accept a
/// future `org-host` reconnection without restarting under PID 1.
pub struct BridgeLease {
    /// Privileged HTTPS listener (`127.0.0.2:443`).
    pub https: TcpListener,
    /// Privileged HTTP redirect listener (`127.0.0.2:80`).
    pub http: TcpListener,
    _control: LocalStream,
}

/// Runs the long-lived unprivileged FD holder loop bound to `socket_path` (`0700` dir, `0600`
/// socket, same-UID peers only).
///
/// Serves `[https, http]` over `SCM_RIGHTS` to each connecting `org-host` instance, waits for
/// that peer's control connection to close, and loops to serve subsequent reconnects until
/// `stop()` returns `true`.
pub fn run_fd_holder(
    socket_path: &Path,
    https: TcpListener,
    http: TcpListener,
    mut stop: impl FnMut() -> bool,
) -> io::Result<()> {
    let listener = LocalListener::bind(socket_path)?;
    let uid = effective_uid();
    loop {
        let Some(mut peer) = listener.accept_same_uid(uid, POLL_INTERVAL, &mut stop)? else {
            return Ok(());
        };
        let deadline = Instant::now() + SEND_TIMEOUT;
        if peer
            .send_fds(BRIDGE_MARKER, &[https.as_fd(), http.as_fd()], deadline)
            .is_err()
        {
            // Peer closed or stalled before receiving the listeners; stay alive for the next peer.
            continue;
        }
        // Stay alive while the control pipe stays open; when org-host restarts and drops its
        // lease, wait_closed returns and we loop back to accept the reconnect.
        peer.wait_closed(POLL_INTERVAL, &mut stop);
        if stop() {
            return Ok(());
        }
    }
}

/// Requests the `:443` and `:80` TCP listeners from the running FD holder at `socket_path`.
pub fn request_listeners(
    socket_path: &Path,
    timeout: Duration,
    fence: &Mutex<()>,
) -> io::Result<BridgeLease> {
    let uid = effective_uid();
    let mut stream = LocalStream::connect_same_uid(socket_path, uid)?;
    let deadline = Instant::now() + timeout;
    let fds = stream
        .recv_fds(2, BRIDGE_MARKER, deadline, fence)
        .map_err(|err| match err {
            RecvFdsError::TimedOut => io::Error::new(
                io::ErrorKind::TimedOut,
                "timed out waiting for local-ingress listeners from FD holder",
            ),
            RecvFdsError::Fatal(inner) | RecvFdsError::Io(inner) => inner,
        })?;
    let mut iter = fds.into_iter();
    let https_fd = iter
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing HTTPS listener FD"))?;
    let http_fd = iter
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing HTTP listener FD"))?;
    let https = rights::tcp_listener(https_fd)?;
    let http = rights::tcp_listener(http_fd)?;
    Ok(BridgeLease {
        https,
        http,
        _control: stream,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn fd_holder_serves_multiple_reconnects_without_exiting() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("run").join(crate::FD_BRIDGE_SOCKET_NAME);
        let https = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = TcpListener::bind("127.0.0.1:0").unwrap();
        let https_port = https.local_addr().unwrap().port();
        let http_port = http.local_addr().unwrap().port();

        let stop = Arc::new(AtomicBool::new(false));
        let holder_stop = Arc::clone(&stop);
        let holder_sock = sock.clone();
        let holder = thread::spawn(move || {
            run_fd_holder(&holder_sock, https, http, || {
                holder_stop.load(Ordering::Acquire)
            })
            .unwrap();
        });

        // Wait briefly for socket bind.
        let deadline = Instant::now() + Duration::from_secs(2);
        while !sock.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(sock.exists(), "FD holder socket should exist");

        let fence = Mutex::new(());
        // First host lease.
        let lease1 = request_listeners(&sock, Duration::from_secs(2), &fence).unwrap();
        assert_eq!(lease1.https.local_addr().unwrap().port(), https_port);
        assert_eq!(lease1.http.local_addr().unwrap().port(), http_port);
        assert!(
            !holder.is_finished(),
            "FD holder must remain alive while lease is held"
        );

        // Drop lease1 (simulating org-host restart) and reconnect without restarting FD holder.
        drop(lease1);
        let lease2 = request_listeners(&sock, Duration::from_secs(2), &fence).unwrap();
        assert_eq!(lease2.https.local_addr().unwrap().port(), https_port);
        assert_eq!(lease2.http.local_addr().unwrap().port(), http_port);
        assert!(
            !holder.is_finished(),
            "FD holder must remain alive across reconnects"
        );

        drop(lease2);
        stop.store(true, Ordering::Release);
        holder.join().unwrap();
    }
}
