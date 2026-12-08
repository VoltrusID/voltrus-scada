//! Process lifecycle signals for load balancers and live clients.
//!
//! * **Draining.** Once a stop is requested, the readiness probe
//!   (`GET /api/v1/health/ready`) answers 503. A Service or load balancer then
//!   stops sending new connections here, while the server keeps answering for
//!   `shutdown_delay_ms` (see `app::serve`).
//! * **Reconnect.** [`request_reconnect`] tells every open live-data WebSocket
//!   to close with code 1012 ("service restart"). Clients reconnect at once and
//!   reach whichever node now serves them. Shutdown calls it after the delay; an
//!   add-on edition calls it when this node stops being the active node of a
//!   redundant pair, so browsers move to the new active node.
//!
//! The state is process-wide, like [`crate::node_role`].

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static DRAINING: AtomicBool = AtomicBool::new(false);

/// Close code sent to WebSocket clients asked to reconnect (RFC 6455: 1012
/// "service restart").
pub const RECONNECT_CLOSE_CODE: u16 = 1012;

fn reconnect_channel() -> &'static tokio::sync::watch::Sender<u64> {
    static TX: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();
    TX.get_or_init(|| tokio::sync::watch::channel(0).0)
}

/// True once a stop was requested: readiness fails from then on.
pub fn is_draining() -> bool {
    DRAINING.load(Ordering::SeqCst)
}

/// Mark the process as stopping. Idempotent.
pub fn begin_draining() {
    if !DRAINING.swap(true, Ordering::SeqCst) {
        tracing::info!("Draining: readiness now answers 503");
    }
}

/// Ask every open live-data WebSocket to reconnect (close code 1012).
pub fn request_reconnect(reason: &str) {
    let tx = reconnect_channel();
    tx.send_modify(|n| *n += 1);
    tracing::info!(
        "Asking {} live connection(s) to reconnect: {reason}",
        tx.receiver_count()
    );
}

/// A receiver for [`request_reconnect`]; `changed()` resolves on the next request
/// after the subscription.
pub fn subscribe_reconnect() -> tokio::sync::watch::Receiver<u64> {
    let mut rx = reconnect_channel().subscribe();
    rx.mark_unchanged();
    rx
}

/// Delay between [`begin_draining`] and closing the listener: how long a
/// Service or load balancer needs to stop routing here. `VOLTRUS_SHUTDOWN_DELAY_MS`
/// overrides the configured value.
pub fn shutdown_delay(configured_ms: u64) -> std::time::Duration {
    let ms = std::env::var("VOLTRUS_SHUTDOWN_DELAY_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(configured_ms);
    std::time::Duration::from_millis(ms.min(120_000))
}

/// Serialises tests that touch the process-wide lifecycle state.
#[cfg(test)]
pub(crate) static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    DRAINING.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reconnect_wakes_subscribers_only_after_they_subscribed() {
        let _guard = TEST_LOCK.lock().await;
        request_reconnect("before");
        let mut rx = subscribe_reconnect();
        assert!(!rx.has_changed().unwrap());
        request_reconnect("test");
        tokio::time::timeout(std::time::Duration::from_secs(1), rx.changed())
            .await
            .expect("woken")
            .unwrap();
    }

    #[test]
    fn shutdown_delay_is_capped() {
        assert_eq!(
            shutdown_delay(5_000),
            std::time::Duration::from_millis(5_000)
        );
        assert_eq!(
            shutdown_delay(10_000_000),
            std::time::Duration::from_millis(120_000)
        );
    }
}
