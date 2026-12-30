use std::collections::{BTreeMap, HashMap, HashSet};

use crate::alarm_eval::{cache_ref, is_simulated_source_type};
use crate::api::generators;
use crate::expression;
use crate::models::{DataPoint, DataSource};
use crate::storage::{SeriesBucket, Storage};

/// Most points per tag that `agg=sampling` (the default) answers with. A
/// window with fewer samples is answered with every one of them; a longer one
/// with the newest sample of each of 2000 equal slices of the window.
pub(crate) const SAMPLING_MAX_POINTS: i64 = 2_000;

/// Most points per tag that `detail=full` answers with. The same rule: every
/// sample when the window holds fewer, an even thinning of the whole window
/// when it holds more. The answer never stops short of the end of the window.
pub(crate) const FULL_MAX_POINTS: i64 = 10_000;

/// What a history series holds per point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A real sample: the newest of each bucket.
    Sampling,
    /// The mean of each bucket.
    Avg,
    /// The mean of each bucket with its lowest and highest sample.
    MinMax,
}

/// How a request's window is cut into buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Plan {
    pub mode: Mode,
    pub bucket_secs: i64,
}

/// Most points one tag's series may have: the cap of the detail asked for,
/// lowered to `per_tag` when given (a share of an answer's point budget, or
/// the width of the chart the client draws).
pub(crate) fn series_cap(agg: &str, full: bool, per_tag: Option<usize>) -> i64 {
    let cap = if full || matches!(agg, "avg" | "minmax") {
        FULL_MAX_POINTS
    } else {
        SAMPLING_MAX_POINTS
    };
    per_tag.map_or(cap, |p| (p as i64).clamp(1, cap))
}

/// Choose the aggregation and bucket width for a request.
///
/// `interval_ms` is the nominal point spacing of the range (see
/// `generators::interval_for_range`). Averages use it, widened if the window
/// would otherwise exceed the point cap. Sampling ignores it: the width is
/// 1 s (every sample) unless the window holds more than the point cap.
/// `per_tag` lowers the cap (see [`series_cap`]).
pub(crate) fn plan(
    agg: &str,
    full: bool,
    start: i64,
    end: i64,
    interval_ms: u64,
    per_tag: Option<usize>,
) -> Plan {
    let mode = match agg {
        "avg" => Mode::Avg,
        "minmax" => Mode::MinMax,
        _ => Mode::Sampling,
    };
    let window = (end - start).max(1);
    let cap = series_cap(agg, full, per_tag);
    // Buckets are aligned to multiples of their width, so a window can touch
    // one more than it spans: width for `cap - 1` keeps the count within `cap`.
    let slots = (cap - 1).max(1);
    let fit = (window + slots - 1) / slots;
    let bucket_secs = match mode {
        Mode::Sampling => fit,
        Mode::Avg | Mode::MinMax => ((interval_ms / 1000) as i64).max(fit),
    }
    .max(1);
    Plan { mode, bucket_secs }
}

/// The points of one tag's buckets for `mode`: real samples for `Sampling`
/// (at the time they were taken), bucket means rounded to two decimals as the
/// generated series are, with the min/max band for `MinMax`.
pub(crate) fn tag_points(series: &[SeriesBucket], mode: Mode) -> (Vec<DataPoint>, Option<Band>) {
    match mode {
        Mode::Sampling => (
            series
                .iter()
                .map(|b| DataPoint {
                    timestamp: b.last_ts,
                    value: b.last,
                })
                .collect(),
            None,
        ),
        Mode::Avg | Mode::MinMax => series_from_buckets(
            series
                .iter()
                .map(|b| Bucket {
                    timestamp: b.start,
                    avg: b.avg,
                    min: b.min,
                    max: b.max,
                })
                .collect(),
            mode == Mode::MinMax,
        ),
    }
}

/// The points of a tag defined by an expression over other tags. The
/// expression is evaluated on each bucket's values of the tags it names (their
/// means, newest samples, or lows and highs, by `mode`), so an expression that
/// is not monotonic in its inputs gets a band that is approximate. A bucket
/// where an input has no data is left out.
pub(crate) fn expression_points(
    expr: &str,
    series: &BTreeMap<String, Vec<SeriesBucket>>,
    mode: Mode,
) -> (Vec<DataPoint>, Option<Band>) {
    let mut by_start: BTreeMap<i64, Vec<(&str, &SeriesBucket)>> = BTreeMap::new();
    for (metric, buckets) in series {
        for b in buckets {
            by_start.entry(b.start).or_default().push((metric, b));
        }
    }
    let eval = |at: &[(&str, &SeriesBucket)], pick: fn(&SeriesBucket) -> f64| {
        let values: HashMap<String, f64> =
            at.iter().map(|(m, b)| (m.to_string(), pick(b))).collect();
        expression::evaluate(expr, &values)
            .ok()
            .filter(|v| v.is_finite())
    };

    let mut buckets = Vec::new();
    let mut points = Vec::new();
    for (start, at) in &by_start {
        match mode {
            Mode::Sampling => {
                if let Some(value) = eval(at, |b| b.last) {
                    let timestamp = at.iter().map(|(_, b)| b.last_ts).max().unwrap_or(*start);
                    points.push(DataPoint { timestamp, value });
                }
            }
            Mode::Avg | Mode::MinMax => {
                if let Some(avg) = eval(at, |b| b.avg) {
                    let (lo, hi) = (eval(at, |b| b.min), eval(at, |b| b.max));
                    let edges = [Some(avg), lo, hi].into_iter().flatten();
                    let (min, max) = edges
                        .fold((f64::INFINITY, f64::NEG_INFINITY), |(mn, mx), v| {
                            (mn.min(v), mx.max(v))
                        });
                    buckets.push(Bucket {
                        timestamp: *start,
                        avg,
                        min,
                        max,
                    });
                }
            }
        }
    }
    match mode {
        Mode::Sampling => (points, None),
        Mode::Avg | Mode::MinMax => series_from_buckets(buckets, mode == Mode::MinMax),
    }
}

/// One tag's answer to a history query.
#[derive(Debug, Default)]
pub(crate) struct TagSeries {
    /// Ascending, one point per time.
    pub points: Vec<DataPoint>,
    /// The low and high of every point, for `agg=minmax`.
    pub band: Option<Band>,
    /// Some samples of the window are not in `points` (see `SAMPLING_MAX_POINTS`).
    pub downsampled: bool,
}

/// The expression a tag is computed from, if it has one.
fn expression_of(ds: &DataSource) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(&ds.source_config)
        .ok()?
        .get("expression")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The history of `sources` over `window` (Unix seconds), in their order: what
/// `/history` and the CSV export both answer. A series is either stored samples
/// or generated, never both. Generated is only the history of a simulated tag
/// (`alarm_eval::is_simulated_source_type`) that has no stored sample at all.
/// One that has some, because values are pushed for it, answers those like any
/// other tag, and no points for a window without any: what a generator would
/// say about an outage is not history.
///
/// `per_tag` caps each series (see [`series_cap`]). Devices are read one at a
/// time and their buckets dropped once turned into points, so a query over
/// many devices holds the buckets of one device at most.
pub(crate) async fn load(
    storage: &Storage,
    sources: &[DataSource],
    agg: &str,
    detail: Option<&str>,
    window: (i64, i64),
    interval_ms: u64,
    per_tag: Option<usize>,
) -> anyhow::Result<Vec<TagSeries>> {
    let (start, end) = window;
    let full = detail == Some("full");
    let plan = plan(agg, full, start, end, interval_ms, per_tag);
    let cap = series_cap(agg, full, per_tag);

    // One query per device: the whole window in buckets, per tag. Only the
    // tags that are asked for are read, unless one of them is an expression,
    // which may name any tag of the device.
    let mut wanted: BTreeMap<String, Option<HashSet<String>>> = BTreeMap::new();
    for ds in sources {
        let (device, metric) = cache_ref(ds);
        let entry = wanted
            .entry(device)
            .or_insert_with(|| Some(Default::default()));
        if expression_of(ds).is_some() && !is_simulated_source_type(&ds.source_type) {
            *entry = None;
        } else if let Some(set) = entry {
            set.insert(metric);
        }
    }
    let mut out: Vec<Option<TagSeries>> = sources.iter().map(|_| None).collect();
    for (device, metrics) in wanted {
        let series = storage
            .query_device_series(&device, start, end, plan.bucket_secs, metrics)
            .await?;
        let of_device: Vec<usize> = (0..sources.len())
            .filter(|&i| cache_ref(&sources[i]).0 == device)
            .collect();

        // Simulated tags with nothing in the window: were they ever fed?
        let empty: Vec<(String, String)> = of_device
            .iter()
            .map(|&i| &sources[i])
            .filter(|ds| is_simulated_source_type(&ds.source_type))
            .map(cache_ref)
            .filter(|(_, metric)| !series.contains_key(metric))
            .collect();
        let never_fed = storage.tags_without_history(empty).await?;

        for i in of_device {
            let ds = &sources[i];
            let location = cache_ref(ds);
            let simulated = is_simulated_source_type(&ds.source_type);
            if simulated && never_fed.contains(&location) {
                out[i] = Some(generated(ds, agg, window, interval_ms, cap));
                continue;
            }
            let buckets = series.get(&location.1);
            // The live value of a simulated tag does not use an expression either.
            let expression = expression_of(ds).filter(|_| !simulated);
            let (points, band) = match (expression, buckets) {
                (Some(expr), _) => expression_points(&expr, &series, plan.mode),
                (None, Some(buckets)) => tag_points(buckets, plan.mode),
                (None, None) => tag_points(&[], plan.mode),
            };
            out[i] = Some(TagSeries {
                points,
                band,
                // Sampling leaves samples out when a bucket held more than one.
                downsampled: plan.mode == Mode::Sampling
                    && buckets.is_some_and(|b| b.iter().any(|b| b.count > 1)),
            });
        }
        // `series` (this device's buckets) is dropped here.
    }
    Ok(out.into_iter().map(Option::unwrap_or_default).collect())
}

/// A simulated tag's history, from its generator: evenly spaced points, at
/// most `cap` of them.
fn generated(
    ds: &DataSource,
    agg: &str,
    (start, end): (i64, i64),
    interval_ms: u64,
    cap: i64,
) -> TagSeries {
    let count = (((end - start) * 1000) / interval_ms.max(1) as i64).min(cap);
    let sub_samples = (interval_ms / 1000).max(1) as usize;
    let mut points = Vec::with_capacity(count.max(0) as usize);
    let mut band = (agg == "minmax").then(Band::default);
    for i in 0..count {
        let timestamp = start + (end - start) * i / count;
        let value = if matches!(agg, "avg" | "minmax") {
            let (avg, low, high) = generators::aggregate_bucket(ds, timestamp as f64, sub_samples);
            if let Some((lows, highs)) = band.as_mut() {
                lows.push(low);
                highs.push(high);
            }
            avg
        } else {
            (generators::generate_value(ds, timestamp as f64) * 100.0).round() / 100.0
        };
        points.push(DataPoint { timestamp, value });
    }
    TagSeries {
        points,
        band,
        downsampled: false,
    }
}

/// One aggregation bucket of a history series.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bucket {
    /// Start of the bucket in Unix seconds.
    pub timestamp: i64,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
}

/// The low and high value of every point of a series.
pub(crate) type Band = (Vec<f64>, Vec<f64>);

/// The averages of `buckets` as a series of points, rounded to two decimals as
/// the generated series are, with their min/max band when `with_band` is set.
pub(crate) fn series_from_buckets(
    buckets: Vec<Bucket>,
    with_band: bool,
) -> (Vec<DataPoint>, Option<Band>) {
    let round = |v: f64| (v * 100.0).round() / 100.0;
    let points = buckets
        .iter()
        .map(|b| DataPoint {
            timestamp: b.timestamp,
            value: round(b.avg),
        })
        .collect();
    let band = with_band.then(|| {
        (
            buckets.iter().map(|b| round(b.min)).collect(),
            buckets.iter().map(|b| round(b.max)).collect(),
        )
    });
    (points, band)
}

/// Narrow the data sources a history request is about.
///
/// `sensor` is one tag key or a comma-separated list of keys (a key that has a
/// comma itself is found on its own, not in a list); `device` is a device id. Both are optional, empty means no filter, and both must match
/// when given.
pub(crate) fn filter_sources(
    sources: Vec<DataSource>,
    sensor: Option<&str>,
    device: Option<&str>,
) -> Vec<DataSource> {
    let keys: Option<HashSet<&str>> = sensor.filter(|s| !s.is_empty()).map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .chain([s])
            .collect()
    });
    let device = device.filter(|d| !d.is_empty());
    sources
        .into_iter()
        .filter(|ds| {
            keys.as_ref()
                .is_none_or(|keys| keys.contains(ds.key.as_str()))
        })
        .filter(|ds| device.is_none_or(|d| ds.device_id == d))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(start: i64, avg: f64, min: f64, max: f64, last: f64, last_ts: i64) -> SeriesBucket {
        SeriesBucket {
            start,
            avg,
            min,
            max,
            last,
            last_ts,
            count: 3,
        }
    }

    #[test]
    fn sampling_plan_keeps_every_sample_until_the_cap() {
        // 30 min: one bucket per second, so every sample is its own point.
        assert_eq!(
            plan("sampling", false, 0, 1800, 10_000, None).bucket_secs,
            1
        );
        // 24 h: 86400 s over 2000 points.
        assert_eq!(
            plan("sampling", false, 0, 86_400, 480_000, None).bucket_secs,
            44
        );
        // Full detail allows 10000 points: a day fits in 9 s buckets.
        assert_eq!(
            plan("sampling", true, 0, 86_400, 1_000, None).bucket_secs,
            9
        );
        assert_eq!(plan("sampling", true, 0, 3_600, 1_000, None).bucket_secs, 1);
        // An empty or reversed window still gives a usable width.
        assert_eq!(plan("sampling", false, 10, 10, 1_000, None).bucket_secs, 1);
        assert_eq!(
            plan("anything else", false, 0, 60, 1_000, None).mode,
            Mode::Sampling
        );
    }

    #[test]
    fn average_plan_follows_the_range_interval() {
        let p = plan("avg", false, 0, 86_400, 480_000, None);
        assert_eq!((p.mode, p.bucket_secs), (Mode::Avg, 480));
        let p = plan("minmax", false, 0, 1_800, 10_000, None);
        assert_eq!((p.mode, p.bucket_secs), (Mode::MinMax, 10));
        // Full detail asks for 1 s buckets, but a long window is widened so the
        // answer stays within the point cap.
        assert_eq!(plan("avg", true, 0, 86_400, 1_000, None).bucket_secs, 9);
    }

    #[test]
    fn a_per_tag_cap_widens_the_buckets() {
        // 24 h in 500 points: 174 s buckets, for sampling and full detail alike.
        assert_eq!(
            plan("sampling", false, 0, 86_400, 480_000, Some(500)).bucket_secs,
            174
        );
        assert_eq!(
            plan("sampling", true, 0, 86_400, 1_000, Some(500)).bucket_secs,
            174
        );
        // Averages keep their interval when it is already coarser.
        assert_eq!(
            plan("avg", false, 0, 86_400, 480_000, Some(500)).bucket_secs,
            480
        );
        // A cap above the detail's own cap does not raise it.
        assert_eq!(
            series_cap("sampling", false, Some(50_000)),
            SAMPLING_MAX_POINTS
        );
        assert_eq!(series_cap("sampling", true, Some(50_000)), FULL_MAX_POINTS);
        assert_eq!(series_cap("minmax", false, None), FULL_MAX_POINTS);
    }

    #[test]
    fn tag_points_by_mode() {
        let series = [
            bucket(100, 20.0, 10.0, 30.0, 25.0, 109),
            bucket(110, 5.0, 5.0, 5.0, 5.0, 110),
        ];
        let (pts, band) = tag_points(&series, Mode::Sampling);
        assert_eq!(
            pts.iter()
                .map(|p| (p.timestamp, p.value))
                .collect::<Vec<_>>(),
            vec![(109, 25.0), (110, 5.0)]
        );
        assert!(band.is_none());
        let (pts, band) = tag_points(&series, Mode::MinMax);
        assert_eq!(
            pts.iter().map(|p| p.timestamp).collect::<Vec<_>>(),
            vec![100, 110]
        );
        assert_eq!(band, Some((vec![10.0, 5.0], vec![30.0, 5.0])));
        assert!(tag_points(&series, Mode::Avg).1.is_none());
    }

    #[test]
    fn expression_points_need_every_input() {
        let mut series = BTreeMap::new();
        series.insert(
            "a".to_string(),
            vec![
                bucket(0, 2.0, 1.0, 3.0, 3.0, 9),
                bucket(10, 4.0, 4.0, 4.0, 4.0, 19),
            ],
        );
        series.insert("b".to_string(), vec![bucket(0, 10.0, 10.0, 10.0, 10.0, 8)]);
        let (pts, _) = expression_points("{a} + {b}", &series, Mode::Avg);
        // Only the first bucket has both inputs.
        assert_eq!(pts.len(), 1);
        assert_eq!(pts[0].value, 12.0);
        let (pts, band) = expression_points("{a} + {b}", &series, Mode::MinMax);
        assert_eq!(pts.len(), 1);
        assert_eq!(band, Some((vec![11.0], vec![13.0])));
        let (pts, _) = expression_points("{a} + {b}", &series, Mode::Sampling);
        assert_eq!((pts[0].timestamp, pts[0].value), (9, 13.0));
    }
}
