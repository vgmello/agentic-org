//! Office stderr without disk waits: readers only queue bytes, one `office-logs` thread writes
//! them. A full queue drops bytes and counts them, so a stalled disk never blocks an office
//! (its stderr pipe keeps draining) or a reader.

use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::host_log;
use crate::logs::RotatingLog;
use crate::sync::lock;

/// Bytes one source may have queued.
const SOURCE_CAP: usize = 256 * 1024;
/// Bytes all sources together may have queued.
const TOTAL_CAP: usize = 8 * 1024 * 1024;
/// Chunks the queue holds.
const CHUNKS: usize = 1024;
/// The longest stderr line the host offers to the observability relay.
const RELAY_LINE: usize = 512;

/// One source's (one office process's) queued and dropped bytes.
#[derive(Debug, Default)]
pub(crate) struct SourceBudget {
    queued: AtomicUsize,
    dropped: AtomicU64,
}

impl SourceBudget {
    #[cfg(test)]
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

struct Chunk {
    log: Arc<Mutex<RotatingLog>>,
    budget: Arc<SourceBudget>,
    bytes: Vec<u8>,
}

/// The host's one queue to its office log writer.
#[derive(Clone)]
pub(crate) struct LogLane {
    tx: Option<SyncSender<Chunk>>,
    total: Arc<AtomicUsize>,
}

impl fmt::Debug for LogLane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogLane").finish_non_exhaustive()
    }
}

impl LogLane {
    /// Starts the writer thread. If it can't start, every offer is dropped and counted.
    pub(crate) fn start() -> Self {
        let (tx, rx) = sync_channel(CHUNKS);
        let total = Arc::new(AtomicUsize::new(0));
        let writer_total = Arc::clone(&total);
        let started = thread::Builder::new()
            .name("office-logs".into())
            .spawn(move || write_all(&rx, &writer_total));
        if let Err(e) = &started {
            host_log::log(&format!("couldn't start the office log writer: {e}"));
        }
        Self {
            tx: started.ok().map(|_| tx),
            total,
        }
    }

    /// Queues `bytes` for `log` without waiting; drops (and counts) what is over budget.
    pub(crate) fn offer(
        &self,
        log: &Arc<Mutex<RotatingLog>>,
        budget: &Arc<SourceBudget>,
        bytes: &[u8],
    ) {
        let n = bytes.len();
        let drop_it = || {
            budget.dropped.fetch_add(n as u64, Ordering::Relaxed);
        };
        let Some(tx) = &self.tx else { return drop_it() };
        if budget.queued.fetch_add(n, Ordering::AcqRel) + n > SOURCE_CAP {
            budget.queued.fetch_sub(n, Ordering::AcqRel);
            return drop_it();
        }
        if self.total.fetch_add(n, Ordering::AcqRel) + n > TOTAL_CAP {
            self.release(budget, n);
            return drop_it();
        }
        let chunk = Chunk {
            log: Arc::clone(log),
            budget: Arc::clone(budget),
            bytes: bytes.to_vec(),
        };
        if tx.try_send(chunk).is_err() {
            self.release(budget, n);
            drop_it();
        }
    }

    fn release(&self, budget: &SourceBudget, n: usize) {
        budget.queued.fetch_sub(n, Ordering::AcqRel);
        self.total.fetch_sub(n, Ordering::AcqRel);
    }
}

fn write_all(rx: &Receiver<Chunk>, total: &AtomicUsize) {
    let mut warned = false;
    for chunk in rx {
        let n = chunk.bytes.len();
        let mut log = lock(&chunk.log);
        let dropped = chunk.budget.dropped.swap(0, Ordering::Relaxed);
        let mut result = Ok(());
        if dropped > 0 {
            result = log.write(format!("[agentic-org: {dropped} bytes dropped]\n").as_bytes());
        }
        result = result.and_then(|()| log.write(&chunk.bytes));
        drop(log);
        chunk.budget.queued.fetch_sub(n, Ordering::AcqRel);
        total.fetch_sub(n, Ordering::AcqRel);
        if let Err(e) = result {
            if !warned {
                host_log::log(&format!("couldn't write an office server's log: {e}"));
                warned = true;
            }
        }
    }
}

/// The stderr copier: drains stderr to the end (so the server never blocks on a full pipe),
/// queueing what it reads for the log writer without ever waiting on the disk, and relaying
/// each complete line of office `office_id` to the observability facade, which keeps only
/// valid `diag.v1` events.
pub(crate) fn copy_stderr(
    mut stderr: impl Read,
    office_id: &str,
    lane: &LogLane,
    log: &Arc<Mutex<RotatingLog>>,
    budget: &Arc<SourceBudget>,
) {
    let mut buf = [0u8; 8192];
    // The current line while it fits a relayable one; `None` skips to the next newline.
    let mut line = Some(Vec::with_capacity(RELAY_LINE));
    loop {
        match stderr.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                lane.offer(log, budget, &buf[..n]);
                for part in buf[..n].split_inclusive(|&b| b == b'\n') {
                    let (text, ended) = match part.split_last() {
                        Some((b'\n', text)) => (text, true),
                        _ => (part, false),
                    };
                    if let Some(l) = line.as_mut().filter(|l| l.len() + text.len() <= RELAY_LINE) {
                        l.extend_from_slice(text);
                    } else {
                        line = None;
                    }
                    if ended {
                        if let Some(l) = &line {
                            org_observability::relay_line(office_id, l);
                        }
                        line = Some(Vec::with_capacity(RELAY_LINE));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn a_stalled_log_never_blocks_the_stderr_reader() {
        let dir = tempfile::tempdir().unwrap();
        let log = Arc::new(Mutex::new(RotatingLog::new(dir.path(), "H", 1 << 30)));
        let budget = Arc::default();
        let lane = LogLane::start();
        let held = lock(&log); // the disk "stalls": the writer can't take the log
        let begun = Instant::now();
        copy_stderr(
            io::Cursor::new(vec![b'x'; 1 << 20]),
            "o",
            &lane,
            &log,
            &budget,
        );
        assert!(begun.elapsed() < Duration::from_secs(1));
        assert!(budget.dropped() > 0);
        drop(held);
    }
}
