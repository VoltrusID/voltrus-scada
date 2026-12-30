//! Process values: the live cache and stored history.

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Access, Ctx, Tool, ToolError, ToolFuture, ToolResult, from_handler, parse_args};
use crate::api::data;
use crate::models::DataQuery;

/// Largest read_history answer, so one call cannot flood the model's context.
/// A caller with a lower limit (`Ctx::max_answer_bytes`, the public endpoint)
/// gets answers sized to that one.
const MAX_HISTORY_BYTES: usize = 400 * 1024;
/// Point budget of one read_history answer before it is sized to the byte
/// limit: about 20 bytes a point with times.
const MAX_HISTORY_POINTS: usize = 20_000;
/// Fewest points a tag may be thinned to so an answer fits; below that the
/// call is refused and the caller asked to narrow it.
const MIN_POINTS_PER_TAG: usize = 24;
/// Bytes a point with its time takes in a history answer, a little over
/// (`"1798644098000,280.3333333333333,"` in `times` and `values`).
const BYTES_PER_POINT: usize = 36;
/// Most queries one read_history call makes while sizing its answer.
const SIZING_ATTEMPTS: usize = 5;

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "read_live_values",
            title: "Read live values",
            description: "Current value of tags, taken from the live cache (what the SCADA \
                screens show right now). Each entry has the tag id, key, name, unit, value \
                (null = no data / device offline) and status: normal, warning, critical or \
                offline, judged against the tag's limits. Pass `keys` (tag keys) to read only \
                some tags, or `screen` for the tags of one screen; with neither, all tags.",
            access: Access::Read,
            destructive: false,
            input_schema: || {
                json!({
                    "type": "object",
                    "properties": {
                        "keys": {"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": 500, "description": "Tag keys to read (see list_tags)."},
                        "screen": {"type": "string", "description": "Only tags of this screen id."}
                    },
                    "additionalProperties": false
                })
            },
            call: read_live_values,
        },
        Tool {
            name: "read_history",
            title: "Read tag history",
            description: "Stored trend data for one or more tags. Pick a `range` preset (30m, 1h, \
                6h, 24h, 7d, 30d) or an absolute window with `from` and `to` (Unix seconds). \
                `agg`: avg (default, bucketed averages), minmax (averages plus min and max per \
                bucket), sampling (raw samples). Result: `data[key] = {values, times (ms), \
                start (ms), interval (ms), count}`; value i is at times[i], or at \
                start + i * interval for an evenly spaced series, which has no `times`. \
                The answer is sized to fit the endpoint's answer limit: with many keys or a \
                long window the series are thinned, and then `downsampled: true`, \
                `bucket_ms` (the span each point stands for) and a `note` say so. \
                Narrow the window or ask for fewer keys to see more detail.",
            access: Access::Read,
            destructive: false,
            input_schema: || {
                json!({
                    "type": "object",
                    "properties": {
                        "keys": {"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": 50, "description": "Tag keys to read (see list_tags)."},
                        "range": {"type": "string", "enum": ["30m", "1h", "6h", "24h", "7d", "30d"], "default": "1h", "description": "Window ending now. Ignored when from/to are given."},
                        "from": {"type": "integer", "minimum": 1, "description": "Window start, Unix seconds. Give together with `to`."},
                        "to": {"type": "integer", "minimum": 1, "description": "Window end, Unix seconds."},
                        "agg": {"type": "string", "enum": ["avg", "minmax", "sampling"], "default": "avg"}
                    },
                    "required": ["keys"],
                    "additionalProperties": false
                })
            },
            call: read_history,
        },
    ]
}

fn read_live_values(ctx: &Ctx, args: Value) -> ToolFuture<'_> {
    Box::pin(async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            keys: Option<Vec<String>>,
            screen: Option<String>,
        }
        let args: Args = parse_args(args)?;
        let state = &ctx.state;
        let mut sources = state
            .storage
            .list_data_sources(args.screen.as_deref())
            .await?;
        if let Some(keys) = &args.keys {
            sources.retain(|s| keys.contains(&s.key));
        }
        let snapshots = state.cache.get_all().await;
        let now = crate::timeutil::now_secs() as f64;
        let values = data::evaluate_data_sources(&sources, &snapshots, now);
        let entries: Vec<Value> = values
            .iter()
            .zip(&sources)
            .map(|(v, s)| {
                json!({
                    "id": v.id,
                    "key": v.key,
                    "name": s.name,
                    "unit": s.unit,
                    "device_id": s.device_id,
                    "value": if v.value.is_finite() { json!(v.value) } else { Value::Null },
                    "status": v.status,
                    "warn": v.warn,
                    "crit": v.crit,
                })
            })
            .collect();
        let missing: Vec<&String> = args
            .keys
            .iter()
            .flatten()
            .filter(|k| !sources.iter().any(|s| &s.key == *k))
            .collect();
        let mut out = json!({
            "values": entries,
            "count": entries.len(),
            "timestamp": crate::timeutil::now_secs(),
        });
        if !missing.is_empty() {
            out["unknown_keys"] = json!(missing);
        }
        Ok(out)
    })
}

/// Remove `times` from the series of a history answer that `which` picks.
/// True when any was removed.
fn drop_times(answer: &mut Value, which: fn(&Value) -> bool) -> bool {
    let mut dropped = false;
    for series in answer["data"]
        .as_object_mut()
        .into_iter()
        .flat_map(|data| data.values_mut())
    {
        if which(series)
            && let Some(series) = series.as_object_mut()
        {
            dropped |= series.remove("times").is_some();
        }
    }
    dropped
}

/// Whether every value of a history series is at `start + i * interval`.
fn is_evenly_spaced(series: &Value) -> bool {
    let (Some(times), Some(start), Some(interval)) = (
        series["times"].as_array(),
        series["start"].as_i64(),
        series["interval"].as_i64(),
    ) else {
        return false;
    };
    (0..)
        .zip(times)
        .all(|(i, t): (i64, _)| t.as_i64() == Some(start + i * interval))
}

/// Most points of any series of a history answer, and the size of the answer
/// with every series emptied (the part that does not shrink with fewer points).
fn series_size(answer: &Value) -> (usize, usize) {
    let mut bare = answer.clone();
    let mut most = 0;
    for series in bare["data"]
        .as_object_mut()
        .into_iter()
        .flat_map(|data| data.values_mut())
    {
        most = most.max(series["values"].as_array().map_or(0, Vec::len));
        if let Some(series) = series.as_object_mut() {
            for k in ["values", "times", "min", "max"] {
                if series.contains_key(k) {
                    series.insert(k.into(), json!([]));
                }
            }
        }
    }
    (most, bare.to_string().len())
}

/// The history of `keys` over `range` within `limit` bytes of JSON: queried
/// with the usual point budget, then again with fewer points a tag (wider
/// buckets, sparser samples) until it fits. Refused only when even
/// [`MIN_POINTS_PER_TAG`] points a tag, or the tags' descriptions alone, do not.
async fn sized_history(
    ctx: &Ctx,
    keys: &[String],
    range: &str,
    agg: &str,
    limit: usize,
) -> ToolResult {
    // Room for what is added after sizing: the downsampling note and
    // `unknown_keys`.
    let slack = 400 + keys.iter().map(|k| k.len() + 3).sum::<usize>();
    let fit = limit.saturating_sub(slack).max(1);
    // A sample with its time takes about 32 bytes: start near what fits, so
    // most calls need one query.
    let first = MAX_HISTORY_POINTS.min(fit / BYTES_PER_POINT);
    let mut budget = first;
    let mut shrunk = first < MAX_HISTORY_POINTS;
    for _ in 0..SIZING_ATTEMPTS {
        let query: DataQuery = serde_json::from_value(json!({
            "sensor": keys.join(","),
            "range": range,
            "agg": agg,
        }))
        .map_err(|e| ToolError::new(e.to_string()))?;
        let mut out = from_handler(
            data::history_answer(&ctx.state, &ctx.user.role, query, Some(budget)).await,
        )
        .await?;
        drop_times(&mut out, is_evenly_spaced);
        let size = out.to_string().len();
        let tags = out["sensors"].as_array().map_or(0, Vec::len).max(1);
        let per_tag = out["points_per_tag"]
            .as_u64()
            .map_or(budget / tags, |p| p as usize);
        if size <= fit {
            mark_thinning(&mut out, range, agg, per_tag, shrunk.then_some(limit));
            return Ok(out);
        }
        let (most, fixed) = series_size(&out);
        if fixed >= fit {
            return Err(ToolError::new(format!(
                "the {tags} tags' descriptions alone exceed this endpoint's {} KB answer limit: \
                 ask for fewer keys",
                limit / 1024
            )));
        }
        if most <= MIN_POINTS_PER_TAG {
            return Err(ToolError::new(format!(
                "even {MIN_POINTS_PER_TAG} points per tag exceed this endpoint's {} KB answer \
                 limit: ask for fewer keys",
                limit / 1024
            )));
        }
        // Points take (size - fixed) bytes now; scale them to what is left,
        // with a margin for longer numbers.
        let share = (fit - fixed) as f64 / (size - fixed).max(1) as f64;
        let next = ((most as f64 * share * 0.92) as usize)
            .min(most - 1)
            .max(MIN_POINTS_PER_TAG);
        budget = next * tags;
        shrunk = true;
    }
    Err(ToolError::new(format!(
        "the history answer does not fit this endpoint's {} KB answer limit: ask for fewer \
         keys or a shorter window",
        limit / 1024
    )))
}

/// Tell the caller when the series hold fewer points than the window has:
/// `downsampled`, the width each point stands for (`bucket_ms`) and, when the
/// answer was thinned to fit `limit` bytes, a note on how to see more detail.
fn mark_thinning(out: &mut Value, range: &str, agg: &str, per_tag: usize, limit: Option<usize>) {
    let (bucket_ms, nominal_ms) = data::history_bucket_ms(range, agg, per_tag);
    let thinned = if agg == "sampling" {
        out["data"]
            .as_object()
            .is_some_and(|d| d.values().any(|s| s["downsampled"] == true))
    } else {
        bucket_ms > nominal_ms
    };
    if agg != "sampling" || thinned {
        out["bucket_ms"] = json!(bucket_ms);
    }
    if !thinned {
        return;
    }
    out["downsampled"] = json!(true);
    let each = if agg == "sampling" {
        "one sample"
    } else {
        "one bucket"
    };
    let why = match limit {
        Some(limit) => format!(
            "to fit this endpoint's {} KB answer limit, at most {per_tag} points per tag",
            limit / 1024
        ),
        None => format!("to at most {per_tag} points per tag"),
    };
    out["note"] = json!(format!(
        "Downsampled {why}: {each} per {} s. For more detail ask for fewer keys or a shorter \
         window.",
        bucket_ms / 1000
    ));
}

fn read_history(ctx: &Ctx, args: Value) -> ToolFuture<'_> {
    Box::pin(async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            keys: Vec<String>,
            range: Option<String>,
            from: Option<i64>,
            to: Option<i64>,
            agg: Option<String>,
        }
        let args: Args = parse_args(args)?;
        if args.keys.is_empty()
            || args
                .keys
                .iter()
                .any(|k| k.trim().is_empty() || k.contains(','))
        {
            return Err(ToolError::new(
                "keys must be a non-empty list of tag keys (no empty entries, no commas)",
            ));
        }
        let agg = args.agg.as_deref().unwrap_or("avg");
        if !matches!(agg, "avg" | "minmax" | "sampling") {
            return Err(ToolError::new("agg must be avg, minmax or sampling"));
        }
        let range = match (args.from, args.to) {
            (Some(from), Some(to)) => {
                if from <= 0 || to <= from {
                    return Err(ToolError::new(
                        "from and to are Unix seconds with 0 < from < to",
                    ));
                }
                // The history handler's custom window is "startMs-endMs".
                format!("{}-{}", from.saturating_mul(1000), to.saturating_mul(1000))
            }
            (None, None) => {
                let preset = args.range.as_deref().unwrap_or("1h");
                if !matches!(preset, "30m" | "1h" | "6h" | "24h" | "7d" | "30d") {
                    return Err(ToolError::new(
                        "range must be one of 30m, 1h, 6h, 24h, 7d, 30d (or use from/to)",
                    ));
                }
                preset.to_string()
            }
            _ => return Err(ToolError::new("give both from and to, or neither")),
        };
        let limit = ctx
            .max_answer_bytes
            .map_or(MAX_HISTORY_BYTES, |b| b.min(MAX_HISTORY_BYTES));
        let mut out = sized_history(ctx, &args.keys, &range, agg, limit).await?;
        let found: Vec<&str> = out["sensors"]
            .as_array()
            .map(|a| a.iter().filter_map(|s| s["key"].as_str()).collect())
            .unwrap_or_default();
        let unknown: Vec<&String> = args
            .keys
            .iter()
            .filter(|k| !found.contains(&k.as_str()))
            .collect();
        if !unknown.is_empty() {
            out["unknown_keys"] = json!(unknown);
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_uneven_series_keep_their_times() {
        let mut answer = json!({"data": {
            "even": {"values": [1, 2, 3], "times": [1000, 2000, 3000], "start": 1000, "interval": 1000},
            "gap": {"values": [1, 2, 3], "times": [1000, 2000, 9000], "start": 1000, "interval": 4000},
        }});
        assert!(drop_times(&mut answer, is_evenly_spaced));
        assert!(answer["data"]["even"].get("times").is_none());
        assert_eq!(answer["data"]["gap"]["times"], json!([1000, 2000, 9000]));
        assert!(drop_times(&mut answer, |_| true));
        assert!(!drop_times(&mut answer, |_| true));
    }
}
