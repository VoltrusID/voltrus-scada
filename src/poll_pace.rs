//! The beat of a poll loop: a cycle starts every interval, counted from the
//! start of the one before. Sleeping the interval *after* a cycle instead
//! makes the real period the interval plus the time the reads took.

use std::time::Duration;
use tokio::time::Instant;

/// Even a device slower than its interval gets this share of it as a pause
/// between two cycles, so it is never read back to back.
const MIN_PAUSE: u32 = 10;

pub struct Pace {
    interval: Duration,
    /// When the running cycle was due to start.
    due: Instant,
}

impl Pace {
    /// The first cycle starts now.
    pub fn new(interval_ms: u64) -> Self {
        Self {
            interval: Duration::from_millis(interval_ms),
            due: Instant::now(),
        }
    }

    /// Wait until the next cycle is due.
    pub async fn wait(&mut self) {
        self.due = next(self.due, Instant::now(), self.interval);
        tokio::time::sleep_until(self.due).await;
    }
}

/// When the cycle after the one due at `due` starts, given that it ended at
/// `now`: on the beat, or after the shortest pause when it ran over. A cycle
/// that ran over moves the beat; missed cycles are not caught up with.
fn next(due: Instant, now: Instant, interval: Duration) -> Instant {
    (due + interval).max(now + interval / MIN_PAUSE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_reads_do_not_lengthen_the_period() {
        let start = Instant::now();
        let mut due = start;
        for _ in 0..100 {
            due = next(due, due + 7 * MS, 50 * MS);
        }
        assert_eq!(due - start, 5000 * MS);
    }

    #[test]
    fn a_device_slower_than_its_interval_still_gets_a_pause() {
        let start = Instant::now();
        let second = next(start, start + 180 * MS, 100 * MS);
        assert_eq!(second - start, 190 * MS);
        // Back on time, it is on the beat again without catching up.
        assert_eq!(next(second, second + 5 * MS, 100 * MS) - second, 100 * MS);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_keeps_the_beat() {
        let start = Instant::now();
        let mut pace = Pace::new(50);
        for _ in 0..4 {
            tokio::time::sleep(20 * MS).await;
            pace.wait().await;
        }
        assert_eq!(start.elapsed(), 200 * MS);
    }
}
