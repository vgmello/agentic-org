//! Office stderr without disk waits: readers only queue bytes, one `office-logs` thread writes
//! them. A full queue drops bytes and counts them, so a stalled disk never blocks an office
//! (its stderr pipe keeps draining) or a reader.

use std::fmt;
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
