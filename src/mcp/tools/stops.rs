//! `explain_stop`: "why did the filler stop?" from stored history.
//!
//! A machine's stops are the times its running tag (a tag named "... Running"
//! or keyed `..._run`) went from non-zero to zero. For each stop the tool
//! reports how long it lasted, the stop code / fault / state tags of the same
//! device just before and during the stop, the other machines that had already
//! stopped at that moment (with their codes: a filler that is blocked because
//! the capper jammed shows the capper here), and the alarms raised around it.
//! It only reads: history, the alarm table and the tag list.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Access, Ctx, Tool, ToolError, ToolFuture, parse_args};
use crate::api::data::history;
use crate::models::{DataPoint, DataSource};

/// Longest window a caller may ask for, in hours.
const MAX_HOURS: i64 = 24 * 7;
/// Other machines looked at, at most.
const MAX_OTHER_MACHINES: usize = 40;
/// Same-device tags in the snapshot of the newest stop, at most.
const MAX_SNAPSHOT_TAGS: usize = 30;
/// How far before a stop another machine's stop still counts as related.
const LOOKBACK_SECS: i64 = 15 * 60;
/// Alarms raised this long before a stop are reported with it.
const ALARM_LEAD_SECS: i64 = 10 * 60;
const MAX_ALARMS: usize = 20;

pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "explain_stop",
        title: "Explain why a machine stopped",
        description: "Why did a machine (or pump, conveyor...) stop? Finds the times its running \
            tag went from running to stopped in the last `hours` (default 6) and, for the newest \
            stops, reports how long each lasted, the device's stop code / fault / state tags \
            before and during the stop, which other machines were already stopped at that moment \
            (with their stop codes, so a filler blocked by a jammed capper shows the capper), and \
            the alarms raised around it. Also a run log: number of stops, downtime and running \
            share in the window. Name the machine with `query` (e.g. \"filler\", \"P-101A\") or \
            give the running tag's key as `tag`. Codes are numbers: see plant_notes in \
            server_info for what they mean on this plant.",
        access: Access::Read,
        destructive: false,
        input_schema: || {
            json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Machine name or part of it, matched against tag names and keys."},
                    "tag": {"type": "string", "description": "Key of the machine's running tag (1 = running), instead of query."},
                    "hours": {"type": "integer", "minimum": 1, "maximum": MAX_HOURS, "default": 6, "description": "Window ending now, in hours."},
                    "stops": {"type": "integer", "minimum": 1, "maximum": 20, "default": 5, "description": "How many of the newest stops to explain."}
                },
                "additionalProperties": false
            })
        },
        call: explain_stop,
    }]
}

/// A tag that says whether a machine runs (1) or not (0).
fn is_running_tag(ds: &DataSource) -> bool {
    let name = ds.name.to_lowercase();
    let key = ds.key.to_lowercase();
    name.contains("running") || name.ends_with(" run") || key.ends_with("_run")
}

/// A tag that says why a machine is stopped.
fn is_reason_tag(ds: &DataSource) -> bool {
    let name = ds.name.to_lowercase();
    [
        "code", "reason", "fault", "state", "trip", "starved", "blocked", "alarm",
    ]
    .iter()
    .any(|w| name.contains(w))
}

/// The machine's name: the running tag's name without "Running" / "Run".
fn machine_name(ds: &DataSource) -> String {
    machine_label(&ds.name)
}

fn machine_label(name: &str) -> String {
    let name = name.trim();
    for suffix in [" Running", " running", " Run", " run"] {
        if let Some(base) = name.strip_suffix(suffix) {
            return base.trim().to_string();
        }
    }
    name.to_string()
}

/// Whether `reason` names the same machine as the running tag `run`: the
/// machine name ("M2 Capper") starts the reason tag's name ("M2 Capper Stop
/// Code"). Keeps a pump's trip tag from being read as another pump's code.
fn same_machine(run: &DataSource, reason: &DataSource) -> bool {
    names_same_machine(&run.name, &reason.name)
}

fn names_same_machine(run: &str, reason: &str) -> bool {
    let machine = machine_label(run).to_lowercase();
    !machine.is_empty() && reason.to_lowercase().starts_with(&machine)
}

fn matches(ds: &DataSource, query: &str) -> bool {
    ds.name.to_lowercase().contains(query) || ds.key.to_lowercase().contains(query)
}

fn iso(ts: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ts)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

/// One stop: from `start` until `end` (`None`: still stopped).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Stop {
    start: i64,
    end: Option<i64>,
    /// The window began with the machine already stopped.
    before_window: bool,
}

/// Stops in a running tag's samples (ascending).
fn find_stops(points: &[DataPoint]) -> Vec<Stop> {
    let mut stops = Vec::new();
    let mut current: Option<Stop> = None;
    let mut prev: Option<bool> = None;
    for p in points {
        let running = p.value > 0.5;
        match (prev, running) {
            (None, false) => {
                current = Some(Stop {
                    start: p.timestamp,
                    end: None,
                    before_window: true,
                });
            }
            (Some(true), false) => {
                current = Some(Stop {
                    start: p.timestamp,
                    end: None,
                    before_window: false,
                });
            }
            (Some(false), true) => {
                if let Some(mut stop) = current.take() {
                    stop.end = Some(p.timestamp);
                    stops.push(stop);
                }
            }
            _ => {}
        }
        prev = Some(running);
    }
    stops.extend(current);
    stops
}

/// The last value at or before `ts`, and the first at or after it.
fn around(points: &[DataPoint], ts: i64) -> (Option<f64>, Option<f64>) {
    let idx = points.partition_point(|p| p.timestamp < ts);
    let before = idx.checked_sub(1).map(|i| points[i].value);
    let at = points.get(idx).map(|p| p.value);
    (before, at)
}

/// The value in effect at `ts` (last sample at or before it).
fn value_at(points: &[DataPoint], ts: i64) -> Option<f64> {
    let idx = points.partition_point(|p| p.timestamp <= ts);
    idx.checked_sub(1).map(|i| points[i].value)
}

fn explain_stop(ctx: &Ctx, args: Value) -> ToolFuture<'_> {
    Box::pin(async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            query: Option<String>,
            tag: Option<String>,
            hours: Option<i64>,
            stops: Option<usize>,
        }
        let args: Args = parse_args(args)?;
        let state = &ctx.state;
        let hours = args.hours.unwrap_or(6).clamp(1, MAX_HOURS);
        let wanted_stops = args.stops.unwrap_or(5).clamp(1, 20);
        let sources = state.storage.list_data_sources(None).await?;
        let running_tags: Vec<&DataSource> = sources.iter().filter(|s| is_running_tag(s)).collect();

        // Which machine.
        let mut other_matches: Vec<String> = Vec::new();
        let target: &DataSource = if let Some(key) = args.tag.as_deref().map(str::trim) {
            sources
                .iter()
                .find(|s| s.key == key)
                .ok_or_else(|| ToolError::new(format!("no tag with key '{key}'")))?
        } else {
            let query = args
                .query
                .as_deref()
                .map(|q| q.trim().to_lowercase())
                .filter(|q| !q.is_empty())
                .ok_or_else(|| {
                    ToolError::new("give `query` (machine name) or `tag` (running tag key)")
                })?;
            let mut found: Vec<&DataSource> = running_tags
                .iter()
                .copied()
                .filter(|s| matches(s, &query))
                .collect();
            if found.is_empty() {
                // A tag of the machine matches ("filler speed"): use its device's running tag.
                let devices: Vec<&str> = sources
                    .iter()
                    .filter(|s| matches(s, &query) && !s.device_id.is_empty())
                    .map(|s| s.device_id.as_str())
                    .collect();
                found = running_tags
                    .iter()
                    .copied()
                    .filter(|s| devices.contains(&s.device_id.as_str()))
                    .collect();
            }
            let Some(first) = found.first().copied() else {
                let names: Vec<&str> = running_tags
                    .iter()
                    .take(40)
                    .map(|s| s.name.as_str())
                    .collect();
                return Err(ToolError::new(format!(
                    "no machine with a running tag matches '{query}'. Machines with a running tag: {}",
                    names.join("; ")
                )));
            };
            other_matches = found
                .iter()
                .skip(1)
                .take(10)
                .map(|s| format!("{} ({})", s.name, s.key))
                .collect();
            first
        };

        let now = crate::timeutil::now_secs();
        let start = now - hours * 3600;
        let load = |srcs: Vec<DataSource>, from: i64, to: i64| async move {
            history::load(
                &state.storage,
                &srcs,
                "sampling",
                Some("full"),
                (from, to),
                1000,
                None,
            )
            .await
        };

        let run_points = load(vec![target.clone()], start, now)
            .await?
            .into_iter()
            .next()
            .map(|s| s.points)
            .unwrap_or_default();
        if run_points.is_empty() {
            return Err(ToolError::new(format!(
                "'{}' ({}) has no stored history in the last {hours} h",
                target.name, target.key
            )));
        }
        let all_stops = find_stops(&run_points);
        let downtime: i64 = all_stops
            .iter()
            .map(|s| s.end.unwrap_or(now) - s.start.max(start))
            .sum();
        let first_ts = run_points[0].timestamp;
        let covered = (now - first_ts).max(1);
        let newest: Vec<Stop> = all_stops.iter().rev().take(wanted_stops).copied().collect();

        let mut out = json!({
            "machine": {"name": machine_name(target), "running_tag": target.key, "device_id": target.device_id},
            "window": {"hours": hours, "from": iso(start), "to": iso(now)},
            "running_now": run_points.last().is_some_and(|p| p.value > 0.5),
            "run_log": {
                "stops": all_stops.len(),
                "downtime_secs": downtime,
                "running_pct": ((covered - downtime).max(0) as f64 * 1000.0 / covered as f64).round() / 10.0,
            },
        });
        if !other_matches.is_empty() {
            out["other_matches"] = json!(other_matches);
        }
        if let Some(notes) = &state.mcp_guard.config().instructions {
            out["plant_notes"] = json!(notes);
        }
        if newest.is_empty() {
            out["summary"] = json!(format!(
                "{} did not stop in the last {hours} h.",
                machine_name(target)
            ));
            out["stops"] = json!([]);
            return Ok(out);
        }

        // Same-device tags (reasons first) and the other machines.
        let lo = newest.iter().map(|s| s.start).min().unwrap_or(start);
        let hi = newest
            .iter()
            .map(|s| s.end.unwrap_or(now))
            .max()
            .unwrap_or(now);
        let mut device_tags: Vec<DataSource> = sources
            .iter()
            .filter(|s| {
                s.key != target.key
                    && !target.device_id.is_empty()
                    && s.device_id == target.device_id
            })
            .cloned()
            .collect();
        device_tags.sort_by_key(|s| !is_reason_tag(s));
        device_tags.truncate(MAX_SNAPSHOT_TAGS);
        let device_series = load(
            device_tags.clone(),
            (lo - 120).max(start - 120),
            (hi + 60).min(now),
        )
        .await?;

        // The other machines: those on the target's screens (its line or area)
        // when it is on any, otherwise every machine with a running tag.
        let mut area: Vec<i64> = Vec::new();
        for screen in state.storage.list_devices().await? {
            let on_screen = state.storage.list_data_sources(Some(&screen.id)).await?;
            if on_screen.iter().any(|s| s.id == target.id) {
                area.extend(on_screen.iter().map(|s| s.id));
            }
        }
        let others: Vec<DataSource> = running_tags
            .iter()
            .filter(|s| s.key != target.key && s.device_id != target.device_id)
            .filter(|s| area.is_empty() || area.contains(&s.id))
            .take(MAX_OTHER_MACHINES)
            .map(|s| (*s).clone())
            .collect();
        // Each other machine's first reason tag (its stop code), when it has one.
        let mut other_reasons: HashMap<String, DataSource> = HashMap::new();
        for o in &others {
            if let Some(r) = sources
                .iter()
                .find(|s| {
                    s.device_id == o.device_id
                        && same_machine(o, s)
                        && is_reason_tag(s)
                        && s.name.to_lowercase().contains("code")
                })
                .or_else(|| {
                    sources.iter().find(|s| {
                        s.device_id == o.device_id && same_machine(o, s) && is_reason_tag(s)
                    })
                })
            {
                other_reasons.insert(o.key.clone(), r.clone());
            }
        }
        let mut other_srcs = others.clone();
        other_srcs.extend(other_reasons.values().cloned());
        let other_series = load(
            other_srcs.clone(),
            lo - LOOKBACK_SECS - 60,
            (hi + 60).min(now),
        )
        .await?;
        let series_of = |key: &str| -> &[DataPoint] {
            other_srcs
                .iter()
                .zip(&other_series)
                .find(|(s, _)| s.key == key)
                .map(|(_, t)| t.points.as_slice())
                .unwrap_or(&[])
        };

        let alarms = state
            .storage
            .list_alarms_between(lo - ALARM_LEAD_SECS, hi + 1)
            .await?;
        let device_keys: Vec<&str> = device_tags
            .iter()
            .map(|s| s.key.as_str())
            .chain([target.key.as_str()])
            .collect();

        let mut stops_out = Vec::new();
        for (n, stop) in newest.iter().enumerate() {
            let at = stop.start;
            let end = stop.end.unwrap_or(now);
            let mut reasons = Vec::new();
            let mut snapshot = Vec::new();
            for (ds, series) in device_tags.iter().zip(&device_series) {
                let (before, during) = around(&series.points, at);
                let entry = json!({"name": ds.name, "key": ds.key, "unit": ds.unit, "before": before, "during": during});
                if is_reason_tag(ds) {
                    reasons.push(entry);
                } else if n == 0 {
                    snapshot.push(entry);
                }
            }
            let mut stopped_others = Vec::new();
            let mut running_others = 0;
            for o in &others {
                let pts = series_of(&o.key);
                match value_at(pts, at) {
                    Some(v) if v <= 0.5 => {
                        // When did it stop? The last running sample before `at`.
                        let idx = pts.partition_point(|p| p.timestamp <= at);
                        let since = pts[..idx]
                            .iter()
                            .rev()
                            .find(|p| p.value > 0.5)
                            .map(|p| p.timestamp);
                        let since_secs = since.map(|t| at - t);
                        if since_secs.is_none_or(|s| s > LOOKBACK_SECS) {
                            continue;
                        }
                        let code = other_reasons.get(&o.key).and_then(|r| {
                            value_at(series_of(&r.key), at)
                                .map(|v| json!({"tag": r.name, "value": v}))
                        });
                        stopped_others.push(json!({
                            "name": machine_name(o),
                            "running_tag": o.key,
                            "stopped_secs_before": since_secs,
                            "code_at_stop": code,
                        }));
                    }
                    Some(_) => running_others += 1,
                    None => {}
                }
            }
            let related_alarms: Vec<Value> = alarms
                .iter()
                .filter(|a| a.triggered_at >= at - ALARM_LEAD_SECS && a.triggered_at <= end)
                // Older stops keep the machine's own alarms only, to stay small.
                .filter(|a| n == 0 || device_keys.contains(&a.source_key.as_str()))
                .map(|a| {
                    json!({
                        "name": a.source_name,
                        "key": a.source_key,
                        "message": a.message,
                        "severity": a.severity,
                        "triggered_at": iso(a.triggered_at),
                        "resolved_at": a.resolved_at.map(iso),
                        "same_machine": device_keys.contains(&a.source_key.as_str()),
                    })
                })
                .collect::<Vec<_>>();
            let mut related_alarms = related_alarms;
            related_alarms.sort_by_key(|a| !a["same_machine"].as_bool().unwrap_or(false));
            related_alarms.truncate(MAX_ALARMS);
            let mut s = json!({
                "stopped_at": iso(at),
                "stopped_at_unix": at,
                "restarted_at": stop.end.map(iso),
                "duration_secs": end - at,
                "ongoing": stop.end.is_none(),
                "reason_tags": reasons,
                "other_machines_stopped": stopped_others,
                "other_machines_running": running_others,
                "alarms": related_alarms,
            });
            if stop.before_window {
                s["started_before_window"] = json!(true);
            }
            if n == 0 && !snapshot.is_empty() {
                s["device_snapshot"] = json!(snapshot);
            }
            stops_out.push(s);
        }

        // One sentence for the newest stop.
        let latest = &stops_out[0];
        let name = machine_name(target);
        let mut summary =
            if latest["started_before_window"] == json!(true) && latest["ongoing"] == json!(true) {
                format!(
                    "{name} was stopped for the whole window (since before {}).",
                    latest["stopped_at"].as_str().unwrap_or("")
                )
            } else {
                format!(
                    "{name} last stopped at {} {} ({} s).",
                    latest["stopped_at"].as_str().unwrap_or(""),
                    if latest["ongoing"] == json!(true) {
                        "and is still stopped"
                    } else {
                        "and restarted"
                    },
                    latest["duration_secs"]
                )
            };
        let codes: Vec<String> = latest["reason_tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some(format!("{} = {}", r["name"].as_str()?, r["during"])))
            .collect();
        if !codes.is_empty() {
            summary.push_str(&format!(" During the stop: {}.", codes.join(", ")));
        }
        let others_txt: Vec<String> = latest["other_machines_stopped"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let name = o["name"].as_str()?;
                let code = o["code_at_stop"]["value"]
                    .as_f64()
                    .map(|v| format!(", code {v}"))
                    .unwrap_or_default();
                Some(format!(
                    "{name} (stopped {} s before{code})",
                    o["stopped_secs_before"]
                ))
            })
            .collect();
        if !others_txt.is_empty() {
            summary.push_str(&format!(
                " Already stopped at that moment: {}.",
                others_txt.join("; ")
            ));
        }
        summary.push_str(&format!(
            " {} stops in the last {hours} h, {} s down in total.",
            all_stops.len(),
            downtime
        ));
        out["summary"] = json!(summary);
        out["stops"] = json!(stops_out);
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(v: &[(i64, f64)]) -> Vec<DataPoint> {
        v.iter()
            .map(|&(timestamp, value)| DataPoint { timestamp, value })
            .collect()
    }

    #[test]
    fn stops_are_running_to_stopped_transitions() {
        let p = pts(&[
            (0, 0.0),
            (5, 1.0),
            (10, 1.0),
            (15, 0.0),
            (20, 0.0),
            (25, 1.0),
            (30, 0.0),
        ]);
        let s = find_stops(&p);
        assert_eq!(
            s,
            vec![
                Stop {
                    start: 0,
                    end: Some(5),
                    before_window: true
                },
                Stop {
                    start: 15,
                    end: Some(25),
                    before_window: false
                },
                Stop {
                    start: 30,
                    end: None,
                    before_window: false
                },
            ]
        );
    }

    #[test]
    fn machine_names_and_their_own_reason_tags() {
        assert_eq!(machine_label("M2 Capper Running"), "M2 Capper");
        assert_eq!(machine_label("Intake Pump P-101B"), "Intake Pump P-101B");
        assert!(names_same_machine(
            "M2 Capper Running",
            "M2 Capper Stop Code"
        ));
        assert!(!names_same_machine(
            "Sludge Pump P-204",
            "Intake Pump P-101B Trip"
        ));
    }

    #[test]
    fn values_around_a_time() {
        let p = pts(&[(0, 1.0), (10, 2.0), (20, 3.0)]);
        assert_eq!(around(&p, 10), (Some(1.0), Some(2.0)));
        assert_eq!(around(&p, 25), (Some(3.0), None));
        assert_eq!(value_at(&p, 15), Some(2.0));
        assert_eq!(value_at(&p, -1), None);
    }
}
