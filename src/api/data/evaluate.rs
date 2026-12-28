use super::*;

/// Evaluate all data sources against current cache, producing DataSourceData[].
pub(crate) fn evaluate_data_sources(
    data_sources: &[DataSource],
    cache_data: &[DeviceSnapshot],
    now: f64,
) -> Vec<DataSourceData> {
    data_sources
        .iter()
        .map(|ds| {
            let tag = if crate::alarm_eval::is_device_source_type(&ds.source_type) {
                // Device or metric not in the cache. A device that was
                // tried and did not answer is in it, offline.
                crate::alarm_eval::resolve(ds, cache_data).unwrap_or(NEVER_READ)
            } else {
                let metric = metric_name(&ds.key, &ds.device_id);
                let snap = cache_data.iter().find(|s| s.device_id == ds.device_id);
                synthetic_value(ds, metric, snap, now)
            };
            tag_data(ds, tag, &crate::alarm_eval::Thresholds::of(ds))
        })
        .collect()
}

/// A tag never read since the start, whose device is not known to be offline.
pub(crate) const NEVER_READ: crate::alarm_eval::TagValue = crate::alarm_eval::TagValue {
    value: f64::NAN,
    quality: crate::quality::Quality::BadNoValue,
    ts_ms: 0,
};

/// The value of a tag no poller reads: one pushed for its device (`snap`)
/// wins, and there is none while that device is offline. Without one, a
/// simulated tag gets its generator's value and any other tag (`api`,
/// `voltrus-plc`, an unknown type) was never read.
pub(crate) fn synthetic_value(
    ds: &DataSource,
    metric: &str,
    snap: Option<&DeviceSnapshot>,
    now: f64,
) -> crate::alarm_eval::TagValue {
    let simulated = crate::alarm_eval::is_simulated_source_type(&ds.source_type);
    snap.and_then(|s| {
        let value = s.metrics.get(metric);
        // Fed before, so not a simulation now: an outage must not turn into
        // made-up good values.
        if s.status != DeviceStatus::Online && (value.is_some() || !simulated) {
            return Some(crate::alarm_eval::TagValue {
                value: f64::NAN,
                quality: crate::quality::Quality::BadCommFailure,
                ts_ms: s.metric_ts(metric),
            });
        }
        Some(crate::alarm_eval::TagValue {
            value: *value?,
            quality: s.quality_of(metric),
            ts_ms: s.metric_ts(metric),
        })
    })
    .unwrap_or_else(|| {
        if !simulated {
            return NEVER_READ;
        }
        crate::alarm_eval::TagValue {
            value: generators::generate_value(ds, now),
            quality: crate::quality::Quality::Good,
            ts_ms: 0,
        }
    })
}

/// A tag's evaluated row: its value, and its status from `thresholds`.
pub(crate) fn tag_data(
    ds: &DataSource,
    tag: crate::alarm_eval::TagValue,
    thresholds: &crate::alarm_eval::Thresholds,
) -> DataSourceData {
    let value = tag.value;
    let status = if value.is_nan() {
        "offline"
    } else {
        match thresholds.condition(value) {
            Some(("critical", _, _)) => "critical",
            Some(_) => "warning",
            None => "normal",
        }
    }
    .to_string();
    DataSourceData {
        id: ds.id,
        key: ds.key.clone(),
        value,
        warn: ds.warn_val,
        crit: ds.crit_val,
        source_type: ds.source_type.clone(),
        status,
        quality: tag.quality,
        ts_ms: (tag.ts_ms > 0).then_some(tag.ts_ms),
    }
}
