//! Store-and-forward for the historian.
//!
//! The persistence pass offers each cycle's new samples to the database. When
//! that write fails (disk full, the file locked by a backup tool, an I/O
//! error), the samples used to be dropped: the device cache holds only the
//! latest value, so everything read between the failure and the recovery was
//! lost. Now they wait in a bounded queue, and every pass writes the queue
//! first, oldest first, before its own samples.
//!
//! The queue is in memory. It survives a database outage, not a crash of the
//! process (the final persistence pass at shutdown still writes it). When it is
//! full the oldest rows go first, counted in [`stats`].

use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::deadband::Record;

/// Rows written to the database in one call while the queue drains.
pub const CHUNK_ROWS: usize = 10_000;

static QUEUED: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Process-wide counters for the readiness probe and `/metrics`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub queued_rows: u64,
    pub dropped_rows: u64,
}

pub fn stats() -> Stats {
    Stats {
        queued_rows: QUEUED.load(Ordering::Relaxed),
        dropped_rows: DROPPED.load(Ordering::Relaxed),
    }
}

/// What one [`HistoryBuffer::write`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Rows that reached the database in this call.
    pub written: usize,
    /// Rows still queued after it.
    pub queued: usize,
    /// Rows dropped in this call because the queue was full.
    pub dropped: usize,
    /// The write error, when one happened.
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct HistoryBuffer {
    pending: VecDeque<Record>,
    max_rows: usize,
}

impl HistoryBuffer {
    pub fn new(max_rows: usize) -> Self {
        Self {
            pending: VecDeque::new(),
            max_rows,
        }
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Queue `records` behind what is already waiting, then write the queue in
    /// chunks, oldest first, through `write`. Stops at the first failed chunk;
    /// what was not written stays queued (bounded by `max_rows`).
    pub async fn write<F, Fut>(&mut self, records: Vec<Record>, mut write: F) -> Outcome
    where
        F: FnMut(Vec<Record>) -> Fut,
        Fut: Future<Output = anyhow::Result<()>>,
    {
        self.pending.extend(records);
        let mut outcome = Outcome::default();
        while !self.pending.is_empty() {
            let n = self.pending.len().min(CHUNK_ROWS);
            let chunk: Vec<Record> = self.pending.iter().take(n).cloned().collect();
            match write(chunk).await {
                Ok(()) => {
                    self.pending.drain(..n);
                    outcome.written += n;
                }
                Err(e) => {
                    outcome.error = Some(format!("{e:#}"));
                    break;
                }
            }
        }
        if self.pending.len() > self.max_rows {
            let excess = self.pending.len() - self.max_rows;
            self.pending.drain(..excess);
            outcome.dropped = excess;
            DROPPED.fetch_add(excess as u64, Ordering::Relaxed);
        }
        outcome.queued = self.pending.len();
        QUEUED.store(outcome.queued as u64, Ordering::Relaxed);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn rec(ts: i64) -> Record {
        ("dev".to_string(), ts, "m".to_string(), ts as f64)
    }

    /// A database that fails the first `fail` calls, then stores everything.
    struct FlakyDb {
        fail: RefCell<usize>,
        stored: RefCell<Vec<Record>>,
    }

    impl FlakyDb {
        fn new(fail: usize) -> Self {
            Self {
                fail: RefCell::new(fail),
                stored: RefCell::new(Vec::new()),
            }
        }
        async fn write(&self, rows: Vec<Record>) -> anyhow::Result<()> {
            let mut fail = self.fail.borrow_mut();
            if *fail > 0 {
                *fail -= 1;
                anyhow::bail!("database is locked");
            }
            self.stored.borrow_mut().extend(rows);
            Ok(())
        }
    }

    #[tokio::test]
    async fn nothing_is_lost_while_the_database_is_down_under_the_cap() {
        let db = FlakyDb::new(3);
        let mut buf = HistoryBuffer::new(1_000);
        for pass in 0..3 {
            let o = buf.write(vec![rec(pass)], |rows| db.write(rows)).await;
            assert!(o.error.is_some());
            assert_eq!(o.queued, pass as usize + 1);
        }
        let o = buf.write(vec![rec(3)], |rows| db.write(rows)).await;
        assert_eq!(o.error, None);
        assert_eq!(o.written, 4);
        assert!(buf.is_empty());
        let ts: Vec<i64> = db.stored.borrow().iter().map(|r| r.1).collect();
        assert_eq!(ts, vec![0, 1, 2, 3], "oldest first, in order");
    }

    #[tokio::test]
    async fn the_oldest_rows_go_when_the_queue_is_full() {
        let db = FlakyDb::new(usize::MAX);
        let mut buf = HistoryBuffer::new(3);
        let o = buf
            .write((0..5).map(rec).collect(), |rows| db.write(rows))
            .await;
        assert_eq!(o.dropped, 2);
        assert_eq!(o.queued, 3);
        let kept: Vec<i64> = buf.pending.iter().map(|r| r.1).collect();
        assert_eq!(kept, vec![2, 3, 4]);
    }

    #[tokio::test]
    async fn a_large_backlog_drains_in_chunks_and_stops_at_a_failure() {
        let db = FlakyDb::new(0);
        let mut buf = HistoryBuffer::new(usize::MAX);
        buf.pending
            .extend((0..(CHUNK_ROWS as i64 * 2 + 5)).map(rec));
        let calls = RefCell::new(0usize);
        let o = buf
            .write(vec![], |rows| {
                *calls.borrow_mut() += 1;
                let fail_now = *calls.borrow() == 2;
                let db = &db;
                async move {
                    if fail_now {
                        anyhow::bail!("disk full");
                    }
                    db.write(rows).await
                }
            })
            .await;
        assert_eq!(o.written, CHUNK_ROWS);
        assert_eq!(o.queued, CHUNK_ROWS + 5);
        assert_eq!(o.error.as_deref(), Some("disk full"));
    }
}
