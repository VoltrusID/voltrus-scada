//! Where a series has no data. History holds only the samples that were
//! stored, so an outage is a longer step between two of them; a line drawn
//! straight across it shows values nobody measured. The rule is the web
//! client's (`client/src/trendGaps.ts`): keep the two alike.

/// Types whose value is stored when it changes, not on every poll: silence
/// is normal for them.
const STORED_ON_CHANGE: [&str; 3] = ["opcua", "iec104", "internal"];

/// A shorter stretch is never a gap: one late or missed poll of a fast tag.
const MIN_GAP_MS: f64 = 10_000.0;

/// The longest silence (ms) that is normal for a tag which is not stored on
/// every reading: its deadband's heartbeat, or infinity without one. 0 for a
/// tag that stores every reading.
pub fn normal_silence_ms(source_type: &str, source_config: &str) -> f64 {
    let config: serde_json::Value = serde_json::from_str(source_config).unwrap_or_default();
    let band = config["history_deadband"].as_f64();
    if band.is_some_and(|band| band >= 0.0) {
        return config["history_max_interval_secs"]
            .as_f64()
            .filter(|secs| *secs > 0.0)
            .map_or(f64::INFINITY, |secs| secs * 1000.0);
    }
    if STORED_ON_CHANGE.contains(&source_type) {
        f64::INFINITY
    } else {
        0.0
    }
}

/// The indices after which a series has no data until its next sample.
/// `times` are ascending Unix ms. A gap is over three times the usual
/// spacing, and over three times that of a neighbour: old history is kept
/// hourly or daily, and that part of a long range is coarse, not empty.
fn gaps_after(times: &[f64], silence_ms: f64) -> Vec<usize> {
    if times.len() < 3 || silence_ms.is_infinite() {
        return Vec::new();
    }
    let steps: Vec<f64> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let mut sorted = steps.clone();
    let middle = (sorted.len() - 1) / 2;
    let usual = *sorted.select_nth_unstable_by(middle, f64::total_cmp).1;
    let limit = (3.0 * usual).max(MIN_GAP_MS).max(1.5 * silence_ms);
    let step = |index: Option<usize>| {
        index
            .and_then(|index| steps.get(index))
            .copied()
            .unwrap_or(f64::INFINITY)
    };
    (0..steps.len())
        .filter(|&index| {
            let neighbour = step(index.checked_sub(1)).min(step(Some(index + 1)));
            steps[index] > limit && steps[index] > 3.0 * neighbour
        })
        .collect()
}

/// `samples` (`(Unix ms, value)`, oldest first) with a `NaN` halfway each
/// gap, where every chart of the console breaks its line. `None` when there
/// is no gap.
pub fn with_breaks(samples: &[(f64, f64)], silence_ms: f64) -> Option<Vec<(f64, f64)>> {
    let times: Vec<f64> = samples.iter().map(|(at, _)| *at).collect();
    let gaps = gaps_after(&times, silence_ms);
    if gaps.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(samples.len() + gaps.len());
    let mut from = 0;
    for gap in gaps {
        out.extend_from_slice(&samples[from..=gap]);
        out.push((f64::midpoint(times[gap], times[gap + 1]), f64::NAN));
        from = gap + 1;
    }
    out.extend_from_slice(&samples[from..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every(from: i32, to: i32, step: usize) -> Vec<f64> {
        (from..=to)
            .step_by(step)
            .map(|at| f64::from(at) * 1000.0)
            .collect()
    }

    #[test]
    fn an_outage_is_a_gap_and_late_polls_and_coarse_history_are_not() {
        let mut times = every(0, 60, 5);
        times.extend(every(660, 720, 5));
        assert_eq!(gaps_after(&times, 0.0), [12]);
        let late = [0.0, 1000.0, 2000.0, 10_000.0, 11_000.0];
        assert!(gaps_after(&late, 0.0).is_empty(), "under ten seconds");
        // Daily rows, then hourly ones: only the seam may show.
        let (day, hour) = (86_400, 3_600);
        let mut old = every(0, 5 * day, 86_400);
        old.extend(every(5 * day + hour, 7 * day, 3_600));
        assert_eq!(gaps_after(&old, 0.0), [4]);
        assert!(gaps_after(&[0.0, 1e9], 0.0).is_empty());
    }

    #[test]
    fn a_tag_stored_on_change_is_only_empty_when_its_heartbeat_is_missed() {
        assert_eq!(normal_silence_ms("modbus", "{}"), 0.0);
        assert_eq!(normal_silence_ms("modbus", "not json"), 0.0);
        assert!(normal_silence_ms("opcua", "").is_infinite());
        assert!(normal_silence_ms("modbus", r#"{"history_deadband": 0.5}"#).is_infinite());
        let heartbeat = normal_silence_ms(
            "opcua",
            r#"{"history_deadband": 0, "history_max_interval_secs": 300}"#,
        );
        assert_eq!(heartbeat, 300_000.0);
        let times = |gap: f64| [0.0, 5e3, 10e3, 10e3 + gap, 15e3 + gap];
        assert!(gaps_after(&times(3_600_000.0), f64::INFINITY).is_empty());
        assert!(gaps_after(&times(300_000.0), heartbeat).is_empty());
        assert_eq!(gaps_after(&times(600_000.0), heartbeat), [2]);
    }

    #[test]
    fn a_break_goes_halfway_the_gap() {
        let samples = [(0.0, 1.0), (5e3, 2.0), (105e3, 3.0), (110e3, 4.0)];
        let broken = with_breaks(&samples, 0.0).expect("a gap");
        assert_eq!(broken.len(), 5);
        assert_eq!(broken[2].0, 55e3);
        assert!(broken[2].1.is_nan());
        assert_eq!((broken[1], broken[3]), (samples[1], samples[2]));
        assert!(with_breaks(&samples[..2], 0.0).is_none());
    }
}
