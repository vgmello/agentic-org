//! Safe non-blocking self-pipe for waking `poll_readable` / `poll_readable_either` loops.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

/// Safe, non-blocking self-pipe used to interrupt [`crate::poll_readable`] or
/// [`crate::poll_readable_either`] immediately when local work arrives.
///
/// Backed by a non-blocking `UnixStream::pair()` so it needs no `unsafe` code. Multiple
/// concurrent [`Self::notify`] calls coalesce into a single wakeup and never block even if the
/// kernel socket buffer is full; call [`Self::drain`] before polling again to clear readiness.
#[derive(Debug)]
pub struct WakePipe {
    read: UnixStream,
    write: Mutex<UnixStream>,
}

impl WakePipe {
    /// Creates a new non-blocking self-pipe pair.
    pub fn new() -> io::Result<Self> {
        let (read, write) = UnixStream::pair()?;
        read.set_nonblocking(true)?;
        write.set_nonblocking(true)?;
        Ok(Self {
            read,
            write: Mutex::new(write),
        })
    }

    /// Signals the pipe so any thread polling its read end wakes immediately.
    ///
    /// Never blocks: if the kernel buffer is already full (`WouldBlock`), the read end is already
    /// readable and the signal is coalesced.
    pub fn notify(&self) {
        let mut w = self.write.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            match w.write(&[1u8]) {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                _ => break,
            }
        }
    }

    /// Drains all pending wake bytes from the read end without blocking.
    pub fn drain(&self) {
        let mut buf = [0u8; 64];
        loop {
            match (&self.read).read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }

    /// Returns the raw file descriptor of the read end for readiness polling.
    pub fn read_fd(&self) -> RawFd {
        self.read.as_raw_fd()
    }
}

impl AsRawFd for WakePipe {
    fn as_raw_fd(&self) -> RawFd {
        self.read.as_raw_fd()
    }
}

impl AsFd for WakePipe {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.read.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{poll_readable, poll_readable_either};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn wake_pipe_is_send_and_sync_and_exposes_consistent_read_fd() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<WakePipe>();

        let pipe = WakePipe::new().unwrap();
        assert_eq!(pipe.read_fd(), pipe.as_raw_fd());
        assert_eq!(pipe.as_fd().as_raw_fd(), pipe.as_raw_fd());
    }

    #[test]
    fn notify_wakes_poll_readable_and_drain_clears_readiness() {
        let pipe = WakePipe::new().unwrap();
        assert!(!poll_readable(pipe.as_raw_fd(), Duration::from_millis(5)).unwrap());

        // Draining an idle pipe is a non-blocking no-op.
        pipe.drain();
        assert!(!poll_readable(pipe.as_raw_fd(), Duration::from_millis(5)).unwrap());

        pipe.notify();
        assert!(poll_readable(pipe.as_raw_fd(), Duration::from_secs(1)).unwrap());

        pipe.drain();
        assert!(!poll_readable(pipe.as_raw_fd(), Duration::from_millis(5)).unwrap());
    }

    #[test]
    fn coalesced_notifications_across_multiple_drain_chunks_clear_completely() {
        let pipe = WakePipe::new().unwrap();
        for _ in 0..256 {
            pipe.notify();
        }
        assert!(poll_readable(pipe.as_raw_fd(), Duration::from_secs(1)).unwrap());
        pipe.drain();
        assert!(!poll_readable(pipe.as_raw_fd(), Duration::from_millis(5)).unwrap());
    }

    #[test]
    fn saturated_write_buffer_never_blocks_notify_and_drains_cleanly() {
        let pipe = WakePipe::new().unwrap();
        let chunk = [1u8; 4096];
        {
            let mut w = pipe.write.lock().unwrap();
            let mut hit_would_block = false;
            for _ in 0..4096 {
                match w.write(&chunk) {
                    Ok(0) => break,
                    Ok(_) => continue,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        hit_would_block = true;
                        break;
                    }
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) => panic!("unexpected write error while saturating pipe: {err}"),
                }
            }
            assert!(hit_would_block, "expected nonblocking write buffer to fill");
        }

        // Calling notify() on a saturated pipe must coalesce without blocking.
        let started = Instant::now();
        pipe.notify();
        assert!(started.elapsed() < Duration::from_millis(200));
        assert!(poll_readable(pipe.as_raw_fd(), Duration::from_secs(1)).unwrap());

        // Draining empties the full buffer and leaves the pipe reusable.
        pipe.drain();
        assert!(!poll_readable(pipe.as_raw_fd(), Duration::from_millis(5)).unwrap());
        pipe.notify();
        assert!(poll_readable(pipe.as_raw_fd(), Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn notify_from_another_thread_interrupts_poll_readable_either() {
        let quiet = WakePipe::new().unwrap();
        let wake = Arc::new(WakePipe::new().unwrap());
        let notifier = Arc::clone(&wake);

        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(15));
            notifier.notify();
        });

        let started = Instant::now();
        let ready =
            poll_readable_either(quiet.as_raw_fd(), wake.as_raw_fd(), Duration::from_secs(2))
                .unwrap();
        let elapsed = started.elapsed();
        handle.join().unwrap();

        assert_eq!(ready, (false, true));
        assert!(elapsed < Duration::from_secs(1));

        wake.drain();
        assert_eq!(
            poll_readable_either(
                quiet.as_raw_fd(),
                wake.as_raw_fd(),
                Duration::from_millis(5)
            )
            .unwrap(),
            (false, false)
        );
    }
}
