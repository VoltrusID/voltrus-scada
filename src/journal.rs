//! A bounded queue of batches waiting for delivery, mirrored on disk in a
//! [`Spool`] so it survives a crash of the process.
//!
//! Each batch is appended to the spool before anything tries to deliver it
//! (write-ahead), so what was accepted is either delivered or still on disk.
//! Delivery reports the sequence number of the last batch it covered (the
//! [`Mark`]); the receiver stores that number together with the data, in one
//! transaction, and gives it back at the next start ([`Journal::restore`]), so
//! a batch is never delivered twice and never skipped.
//!
//! Used by the historian (`crate::history_buffer`), the event writer
//! (`crate::events`) and the MQTT publisher (`crate::mqtt_publisher`).

use std::collections::VecDeque;
use std::future::Future;
use std::path::Path;

use anyhow::Result;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::spool::Spool;

/// Rows handed to one delivery call while a backlog drains.
pub const CHUNK_ROWS: usize = 10_000;
/// A spool file is rewritten when it is this large and holds more than twice
/// what is still pending.
const COMPACT_MIN_BYTES: u64 = 1024 * 1024;
/// A spool whose frames were all delivered is emptied once it is this large.
const RESET_AT_BYTES: u64 = 256 * 1024;

/// What a delivery covered: the spool's id and its last batch's number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub spool_id: String,
    pub seq: u64,
}

#[derive(Debug)]
struct Batch<T> {
    /// 0 when the batch is only in memory (no spool, or the append failed).
    seq: u64,
    rows: Vec<T>,
    /// Encoded size, for deciding when to compact the spool.
    bytes: u64,
}

/// What one [`Journal::drain`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Rows delivered in this call.
    pub written: usize,
    /// Rows still pending after it.
    pub queued: usize,
    /// Rows dropped because the queue was full (in this call's push).
    pub dropped: usize,
    /// The delivery error, when one happened.
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct Journal<T> {
    pending: VecDeque<Batch<T>>,
    rows: usize,
    max_rows: usize,
    spool: Option<Spool>,
    name: &'static str,
    spool_error_logged: bool,
}

impl<T: Serialize + DeserializeOwned + Clone> Journal<T> {
    /// A queue kept in memory only.
    pub fn in_memory(name: &'static str, max_rows: usize) -> Self {
        Self {
            pending: VecDeque::new(),
            rows: 0,
            max_rows,
            spool: None,
            name,
            spool_error_logged: false,
        }
    }

    /// A queue mirrored in the spool at `path`. The batches found there are
    /// loaded; call [`Journal::restore`] with the receiver's mark before use.
    pub fn open(name: &'static str, path: &Path, sync: bool, max_rows: usize) -> Result<Self> {
        let (spool, frames) = Spool::open(path, sync)?;
        let mut journal = Self::in_memory(name, max_rows);
        for frame in frames {
            match rmp_serde::from_slice::<Vec<T>>(&frame.payload) {
                Ok(rows) => {
                    journal.rows += rows.len();
                    journal.pending.push_back(Batch {
                        seq: frame.seq,
                        rows,
                        bytes: frame.payload.len() as u64,
                    });
                }
                Err(e) => tracing::warn!(
                    "{}: spool frame {} could not be read, skipped: {e}",
                    name,
                    frame.seq
                ),
            }
        }
        journal.spool = Some(spool);
        Ok(journal)
    }

    /// Forget the batches the receiver already has (`delivered` is the last
    /// number it stored, 0 for none). Returns the rows still pending.
    pub fn restore(&mut self, delivered: u64) -> usize {
        while self
            .pending
            .front()
            .is_some_and(|b| b.seq != 0 && b.seq <= delivered)
        {
            let b = self.pending.pop_front().unwrap();
            self.rows -= b.rows.len();
        }
        if let Some(spool) = &mut self.spool {
            spool.skip_past(delivered);
        }
        self.enforce_cap();
        self.tidy_spool();
        self.rows
    }

    pub fn spool_id(&self) -> Option<&str> {
        self.spool.as_ref().map(|s| s.id())
    }

    /// Rows pending.
    pub fn len(&self) -> usize {
        self.rows
    }

    pub fn is_empty(&self) -> bool {
        self.rows == 0
    }

    pub fn spool_bytes(&self) -> u64 {
        self.spool.as_ref().map_or(0, |s| s.file_len())
    }

    /// Queue `rows` behind what is pending, on disk first. Returns the rows
    /// dropped from the front because the queue went over its limit.
    pub fn push(&mut self, rows: Vec<T>) -> usize {
        if rows.is_empty() {
            return 0;
        }
        let mut seq = 0;
        let mut bytes = 0;
        if let Some(spool) = &mut self.spool {
            match rmp_serde::to_vec(&rows)
                .map_err(anyhow::Error::from)
                .and_then(|enc| {
                    bytes = enc.len() as u64;
                    spool.append(&enc)
                }) {
                Ok(s) => {
                    seq = s;
                    self.spool_error_logged = false;
                }
                Err(e) => {
                    if !self.spool_error_logged {
                        tracing::error!(
                            "{}: writing the spool {} failed, keeping the data in memory only: {e:#}",
                            self.name,
                            spool.path().display()
                        );
                        self.spool_error_logged = true;
                    }
                }
            }
        }
        self.rows += rows.len();
        self.pending.push_back(Batch { seq, rows, bytes });
        self.enforce_cap()
    }

    /// Deliver the pending rows in chunks of whole batches, oldest first,
    /// through `deliver`. Stops at the first failure; what was not delivered
    /// stays pending.
    pub async fn drain<F, Fut>(&mut self, mut deliver: F) -> Outcome
    where
        F: FnMut(Vec<T>, Option<Mark>) -> Fut,
        Fut: Future<Output = anyhow::Result<()>>,
    {
        let mut outcome = Outcome::default();
        while !self.pending.is_empty() {
            let mut take = 0;
            let mut n_rows = 0;
            for b in &self.pending {
                if take > 0 && n_rows + b.rows.len() > CHUNK_ROWS {
                    break;
                }
                take += 1;
                n_rows += b.rows.len();
            }
            let mut rows = Vec::with_capacity(n_rows);
            let mut last_seq = 0;
            for b in self.pending.iter().take(take) {
                rows.extend(b.rows.iter().cloned());
                last_seq = last_seq.max(b.seq);
            }
            let mark = match (&self.spool, last_seq) {
                (Some(s), seq) if seq > 0 => Some(Mark {
                    spool_id: s.id().to_string(),
                    seq,
                }),
                _ => None,
            };
            match deliver(rows, mark).await {
                Ok(()) => {
                    for _ in 0..take {
                        let b = self.pending.pop_front().unwrap();
                        self.rows -= b.rows.len();
                    }
                    outcome.written += n_rows;
                }
                Err(e) => {
                    outcome.error = Some(format!("{e:#}"));
                    break;
                }
            }
        }
        self.tidy_spool();
        outcome.queued = self.rows;
        outcome
    }

    /// Every pending row, oldest first.
    pub fn rows(&self) -> impl Iterator<Item = &T> {
        self.pending.iter().flat_map(|b| b.rows.iter())
    }

    /// The oldest pending batch and its number (0: memory only).
    pub fn front(&self) -> Option<(u64, &[T])> {
        self.pending.front().map(|b| (b.seq, b.rows.as_slice()))
    }

    /// The oldest batch was delivered.
    pub fn pop_front(&mut self) {
        if let Some(b) = self.pending.pop_front() {
            self.rows -= b.rows.len();
        }
        self.tidy_spool();
    }

    /// Drop rows from the front until the queue fits its limit.
    fn enforce_cap(&mut self) -> usize {
        let mut dropped = 0;
        while self.rows > self.max_rows {
            let excess = self.rows - self.max_rows;
            let front = self.pending.front_mut().unwrap();
            if front.rows.len() <= excess {
                let b = self.pending.pop_front().unwrap();
                self.rows -= b.rows.len();
                dropped += b.rows.len();
            } else {
                let keep = front.rows.len() - excess;
                front.bytes = front.bytes * keep as u64 / front.rows.len() as u64;
                front.rows.drain(..excess);
                self.rows -= excess;
                dropped += excess;
            }
        }
        dropped
    }

    /// Empty the spool when nothing is pending; rewrite it when it holds
    /// mostly delivered or dropped batches.
    fn tidy_spool(&mut self) {
        let Some(spool) = &mut self.spool else { return };
        let result = if self.pending.is_empty() {
            // Delivered frames stay until the file is worth emptying: emptying
            // it after every delivery costs a metadata write each time.
            if spool.file_len() > RESET_AT_BYTES {
                spool.reset()
            } else {
                Ok(())
            }
        } else {
            let live: u64 = self.pending.iter().map(|b| b.bytes + 16).sum();
            if spool.file_len() > COMPACT_MIN_BYTES && spool.file_len() > live * 2 {
                let encoded: Vec<(u64, Vec<u8>)> = self
                    .pending
                    .iter()
                    .filter(|b| b.seq != 0)
                    .filter_map(|b| rmp_serde::to_vec(&b.rows).ok().map(|e| (b.seq, e)))
                    .collect();
                spool.rewrite(encoded.iter().map(|(s, e)| (*s, e.as_slice())))
            } else {
                Ok(())
            }
        };
        if let Err(e) = result {
            tracing::warn!("{}: tidying the spool failed: {e:#}", self.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    type Row = (String, i64);

    fn row(i: i64) -> Row {
        ("t".to_string(), i)
    }

    #[derive(Default)]
    struct Db {
        rows: RefCell<Vec<Row>>,
        mark: RefCell<u64>,
        fail: RefCell<bool>,
    }

    impl Db {
        async fn deliver(&self, rows: Vec<Row>, mark: Option<Mark>) -> anyhow::Result<()> {
            if *self.fail.borrow() {
                anyhow::bail!("database is locked");
            }
            self.rows.borrow_mut().extend(rows);
            if let Some(m) = mark {
                *self.mark.borrow_mut() = m.seq;
            }
            Ok(())
        }
        fn ts(&self) -> Vec<i64> {
            self.rows.borrow().iter().map(|r| r.1).collect()
        }
    }

    #[tokio::test]
    async fn a_crash_during_an_outage_loses_nothing_and_repeats_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        let db = Db::default();

        let mut j = Journal::<Row>::open("test", &path, false, 1_000).unwrap();
        j.restore(*db.mark.borrow());
        j.push(vec![row(0), row(1)]);
        j.drain(|r, m| db.deliver(r, m)).await;
        *db.fail.borrow_mut() = true;
        for i in 2..5 {
            j.push(vec![row(i)]);
            assert!(j.drain(|r, m| db.deliver(r, m)).await.error.is_some());
        }
        drop(j); // kill -9: memory gone

        *db.fail.borrow_mut() = false;
        let mut j = Journal::<Row>::open("test", &path, false, 1_000).unwrap();
        assert_eq!(j.restore(*db.mark.borrow()), 3, "the queued rows are back");
        j.push(vec![row(5)]);
        let o = j.drain(|r, m| db.deliver(r, m)).await;
        assert_eq!(o.error, None);
        assert_eq!(db.ts(), vec![0, 1, 2, 3, 4, 5]);
        // Delivered frames may stay in the file; a reopen skips them.
        drop(j);
        let mut j = Journal::<Row>::open("test", &path, false, 1_000).unwrap();
        assert_eq!(j.restore(*db.mark.borrow()), 0);
    }

    #[tokio::test]
    async fn a_crash_after_delivery_but_before_the_spool_is_emptied_repeats_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        let db = Db::default();
        let mut j = Journal::<Row>::open("test", &path, false, 1_000).unwrap();
        j.restore(0);
        j.push(vec![row(1)]);
        // Delivered, then the process dies before tidying the spool.
        let (seq, rows) = j.front().map(|(s, r)| (s, r.to_vec())).unwrap();
        db.rows.borrow_mut().extend(rows);
        *db.mark.borrow_mut() = seq;
        drop(j);
        let mut j = Journal::<Row>::open("test", &path, false, 1_000).unwrap();
        assert_eq!(j.restore(*db.mark.borrow()), 0);
        j.push(vec![row(2)]);
        j.drain(|r, m| db.deliver(r, m)).await;
        assert_eq!(db.ts(), vec![1, 2]);
        // The emptied spool keeps counting past the delivered mark.
        drop(j);
        let mut j = Journal::<Row>::open("test", &path, false, 1_000).unwrap();
        j.restore(*db.mark.borrow());
        j.push(vec![row(3)]);
        assert_eq!(j.front().unwrap().0, 3);
    }

    #[tokio::test]
    async fn the_oldest_rows_go_when_full_and_stay_gone_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        let mut j = Journal::<Row>::open("test", &path, false, 3).unwrap();
        j.restore(0);
        assert_eq!(j.push((0..5).map(row).collect()), 2);
        assert_eq!(j.len(), 3);
        drop(j);
        let mut j = Journal::<Row>::open("test", &path, false, 3).unwrap();
        assert_eq!(j.restore(0), 3);
        let kept: Vec<i64> = j.front().unwrap().1.iter().map(|r| r.1).collect();
        assert_eq!(kept, vec![2, 3, 4]);
    }

    #[tokio::test]
    async fn chunks_hold_whole_batches_and_stop_at_a_failure() {
        let db = Db::default();
        let mut j = Journal::<Row>::in_memory("test", usize::MAX);
        for i in 0..3 {
            j.push(
                (0..(CHUNK_ROWS as i64 / 2 + 1))
                    .map(|k| row(i * 100_000 + k))
                    .collect(),
            );
        }
        let calls = RefCell::new(0usize);
        let o = j
            .drain(|r, m| {
                *calls.borrow_mut() += 1;
                let fail_now = *calls.borrow() == 2;
                let db = &db;
                async move {
                    if fail_now {
                        anyhow::bail!("disk full");
                    }
                    db.deliver(r, m).await
                }
            })
            .await;
        // One batch fits a chunk with another only when both are under it.
        assert_eq!(o.written, CHUNK_ROWS / 2 + 1);
        assert_eq!(o.queued, 2 * (CHUNK_ROWS / 2 + 1));
        assert_eq!(o.error.as_deref(), Some("disk full"));
    }

    #[tokio::test]
    async fn a_long_outage_rewrites_the_spool_instead_of_growing_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        let mut j = Journal::<Row>::open("test", &path, false, 2_000).unwrap();
        j.restore(0);
        for i in 0..400 {
            j.push((0..100).map(|k| row(i * 100 + k)).collect());
            j.drain(|_, _| async { anyhow::bail!("down") }).await;
        }
        assert_eq!(j.len(), 2_000);
        assert!(
            j.spool_bytes() < 2 * COMPACT_MIN_BYTES,
            "spool stays bounded: {} bytes",
            j.spool_bytes()
        );
        drop(j);
        let mut j = Journal::<Row>::open("test", &path, false, 2_000).unwrap();
        assert_eq!(j.restore(0), 2_000);
        assert_eq!(j.front().unwrap().1[0].1, 38_000);
    }
}
