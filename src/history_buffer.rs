//! Store-and-forward for the historian.
//!
//! The persistence pass offers each cycle's new samples to the database. When
//! that write fails (disk full, the file locked by a backup tool, an I/O
//! error), the samples wait in a bounded queue, and every pass writes the queue
//! first, oldest first, before its own samples.
//!
//! The queue is a [`Journal`]: each pass's samples are appended to a spool file
//! next to the database (`<db>.historian.spool`) before the database write, and
//! the database stores the spool's mark in the same transaction as the rows.
//! At start the samples the database does not have yet are read back from the
//! spool and written first. A crash of the process (`kill -9`, power cut with
//! `historian_spool_sync`) therefore loses at most the pass it was in the middle
//! of selecting; before 0.60 it lost the whole queue. When the queue is full the
//! oldest rows go first, counted in [`stats`].

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::deadband::Record;
use crate::journal::Journal;
pub use crate::journal::{CHUNK_ROWS, Mark, Outcome};

static QUEUED: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static RESTORED: AtomicU64 = AtomicU64::new(0);

/// Process-wide counters for the readiness probe and `/metrics`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub queued_rows: u64,
    pub dropped_rows: u64,
    /// Rows read back from the spool at the last start.
    pub restored_rows: u64,
}

pub fn stats() -> Stats {
    Stats {
        queued_rows: QUEUED.load(Ordering::Relaxed),
        dropped_rows: DROPPED.load(Ordering::Relaxed),
        restored_rows: RESTORED.load(Ordering::Relaxed),
    }
}

/// Where the historian's spool lives for the database at `db_path`; `None` for
/// an in-memory database.
pub fn spool_path(db_path: &str) -> Option<PathBuf> {
    if db_path.is_empty() || db_path == ":memory:" {
        return None;
    }
    Some(PathBuf::from(format!("{db_path}.historian.spool")))
}

#[derive(Debug)]
pub struct HistoryBuffer {
    journal: Journal<Record>,
}

impl HistoryBuffer {
    /// A queue in memory only (tests, in-memory databases).
    pub fn new(max_rows: usize) -> Self {
        Self {
            journal: Journal::in_memory("historian", max_rows),
        }
    }

    /// A queue mirrored in the spool at `path`. Falls back to memory only
    /// (and says so) when the spool cannot be opened.
    pub fn with_spool(path: &Path, sync: bool, max_rows: usize) -> Self {
        match Journal::open("historian", path, sync, max_rows) {
            Ok(journal) => Self { journal },
            Err(e) => {
                tracing::error!(
                    "Historian spool {} could not be opened, samples are queued in memory only: {e:#}",
                    path.display()
                );
                Self::new(max_rows)
            }
        }
    }

    pub fn spool_id(&self) -> Option<&str> {
        self.journal.spool_id()
    }

    /// Drop what the database already has (its mark for this spool) and
    /// return the samples still to be written.
    pub fn restore(&mut self, delivered: u64) -> usize {
        let n = self.journal.restore(delivered);
        RESTORED.store(n as u64, Ordering::Relaxed);
        QUEUED.store(n as u64, Ordering::Relaxed);
        n
    }

    pub fn len(&self) -> usize {
        self.journal.len()
    }

    pub fn is_empty(&self) -> bool {
        self.journal.is_empty()
    }

    /// Queue `records` behind what is already waiting (on disk first), then
    /// write the queue in chunks, oldest first, through `write`, which gets
    /// the rows and the spool mark to store with them. Stops at the first
    /// failed chunk; what was not written stays queued (bounded).
    pub async fn write<F, Fut>(&mut self, records: Vec<Record>, write: F) -> Outcome
    where
        F: FnMut(Vec<Record>, Option<Mark>) -> Fut,
        Fut: Future<Output = anyhow::Result<()>>,
    {
        let dropped = self.journal.push(records);
        if dropped > 0 {
            DROPPED.fetch_add(dropped as u64, Ordering::Relaxed);
        }
        let mut outcome = self.journal.drain(write).await;
        outcome.dropped = dropped;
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
            let o = buf.write(vec![rec(pass)], |rows, _| db.write(rows)).await;
            assert!(o.error.is_some());
            assert_eq!(o.queued, pass as usize + 1);
        }
        let o = buf.write(vec![rec(3)], |rows, _| db.write(rows)).await;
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
            .write((0..5).map(rec).collect(), |rows, _| db.write(rows))
            .await;
        assert_eq!(o.dropped, 2);
        assert_eq!(o.queued, 3);
    }

    /// The whole chain against a real database file: samples queued while the
    /// database refuses writes survive a crash and are written once after it.
    #[tokio::test]
    async fn samples_queued_during_an_outage_survive_a_crash_into_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("data.db");
        let db_path = db_path.to_str().unwrap();
        let storage = crate::storage::Storage::new(db_path).unwrap();
        let spool = spool_path(db_path).unwrap();

        let mut buf = HistoryBuffer::with_spool(&spool, true, 1_000);
        let id = buf.spool_id().unwrap().to_string();
        buf.restore(storage.spool_mark(&id).await.unwrap());
        let s = storage.clone();
        buf.write(vec![rec(1)], move |rows, mark| {
            let s = s.clone();
            async move { s.insert_batch_marked(&rows, mark).await }
        })
        .await;
        for ts in 2..5 {
            let o = buf
                .write(vec![rec(ts)], |_, _| async {
                    anyhow::bail!("database is locked")
                })
                .await;
            assert_eq!(o.queued as i64, ts - 1);
        }
        drop(buf); // the process dies with three samples queued

        let mut buf = HistoryBuffer::with_spool(&spool, true, 1_000);
        assert_eq!(buf.spool_id(), Some(id.as_str()));
        assert_eq!(buf.restore(storage.spool_mark(&id).await.unwrap()), 3);
        let s = storage.clone();
        let o = buf
            .write(vec![rec(5)], move |rows, mark| {
                let s = s.clone();
                async move { s.insert_batch_marked(&rows, mark).await }
            })
            .await;
        assert_eq!(o.error, None);
        assert_eq!(o.written, 4);
        let stored = storage.count_telemetry_rows("dev", "m").await.unwrap();
        assert_eq!(stored, 5, "every sample once");
    }
}
