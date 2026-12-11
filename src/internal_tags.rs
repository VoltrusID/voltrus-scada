//! Internal tags: tags with no device behind them, like WinCC OA's internal
//! datapoints. A script, flow, page or operator writes one through the command
//! queue (write policy, audit) and the value is in effect at once; it lives in
//! the cache under the device [`DEVICE`], so history, alarms, deadbands,
//! screens and the tag API treat it like any device tag. The last value is
//! stored (`internal_tag_values`), loaded at start, replicated to the standby
//! of a redundant pair with the rest of the database, and loaded again when
//! the standby takes over (docs/scripting.md#internal-tags).

use crate::cache::DeviceCache;
use crate::quality::Quality;
use crate::storage::Storage;

/// The cache device of internal tags.
pub const DEVICE: &str = "internal";

/// How often a passive node reads the replicated values, so its screens show
/// them and a takeover starts from them.
const PASSIVE_RELOAD: std::time::Duration = std::time::Duration::from_secs(2);

/// Put every stored value into the cache. Answers how many.
pub async fn load(storage: &Storage, cache: &DeviceCache) -> anyhow::Result<usize> {
    let values = storage.list_internal_values().await?;
    let n = values.len();
    if n > 0 {
        cache
            .merge_readings(
                DEVICE,
                values
                    .iter()
                    .map(|(k, v, ts)| (k.as_str(), *v, Quality::Good, Some(*ts))),
            )
            .await;
    }
    Ok(n)
}

/// Write `value` to internal tag `key`: stored first, then in the cache.
pub async fn store(storage: &Storage, key: &str, value: f64) -> anyhow::Result<i64> {
    anyhow::ensure!(value.is_finite(), "the value must be a finite number");
    let ts = crate::timeutil::now_millis();
    storage.set_internal_value(key, value, ts).await?;
    Ok(ts)
}

/// Make a stored value the cached one.
pub async fn apply(cache: &DeviceCache, key: &str, value: f64, ts_ms: i64) {
    cache
        .merge_readings(DEVICE, [(key, value, Quality::Good, Some(ts_ms))])
        .await;
}

/// Load the values now, and keep a passive node's cache in step with the
/// replicated table; on a takeover, load them once more.
pub fn spawn(storage: Storage, cache: DeviceCache) {
    tokio::spawn(async move {
        match load(&storage, &cache).await {
            Ok(n) if n > 0 => tracing::info!("Loaded the last value of {n} internal tag(s)"),
            Ok(_) => {}
            Err(e) => tracing::error!("Loading internal tag values failed: {e:#}"),
        }
        let mut was_active = crate::node_role::is_active();
        let mut last = std::time::Instant::now();
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));
        loop {
            tick.tick().await;
            let active = crate::node_role::is_active();
            let takeover = active && !was_active;
            let passive_due = !active && last.elapsed() >= PASSIVE_RELOAD;
            was_active = active;
            if takeover || passive_due {
                last = std::time::Instant::now();
                match load(&storage, &cache).await {
                    Ok(n) if takeover => {
                        tracing::info!("Took over: loaded the last value of {n} internal tag(s)")
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("Loading internal tag values failed: {e:#}"),
                }
            }
        }
    });
}
