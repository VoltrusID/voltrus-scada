use std::collections::HashMap;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SimConfig {
    pub data_type: String,
    #[serde(flatten)]
    pub params: HashMap<String, serde_json::Value>,
}

pub fn generate_value(config: &SimConfig, elapsed_secs: f64) -> f64 {
    match config.data_type.as_str() {
        "sinusoidal" => sinusoidal(&config.params, elapsed_secs),
        "random_walk" => random_walk(&config.params, elapsed_secs),
        "step" => step(&config.params, elapsed_secs),
        "constant" => constant(&config.params),
        "square_wave" => square_wave(&config.params, elapsed_secs),
        _ => 0.0,
    }
}

fn get_f(params: &HashMap<String, serde_json::Value>, key: &str, default: f64) -> f64 {
    params.get(key).and_then(|v| v.as_f64()).unwrap_or(default)
}

fn sinusoidal(params: &HashMap<String, serde_json::Value>, t: f64) -> f64 {
    let amplitude = get_f(params, "amplitude", 1.0);
    let center = get_f(params, "center", 0.0);
    let period_sec = get_f(params, "period_sec", 60.0);
    let noise_pct = get_f(params, "noise_pct", 0.0);
    let value = center + amplitude * (2.0 * std::f64::consts::PI * t / period_sec).sin();
    apply_noise(value, noise_pct)
}

fn random_walk(params: &HashMap<String, serde_json::Value>, _t: f64) -> f64 {
    let start_value = get_f(params, "start_value", 0.0);
    let step_size = get_f(params, "step_size", 0.1);
    let min = get_f(params, "min", -100.0);
    let max = get_f(params, "max", 100.0);
    let mut rng = rand::rng();
    let delta: f64 = rand::Rng::random_range(&mut rng, -step_size..step_size);
    let value = start_value + delta;
    value.clamp(min, max)
}

fn step(params: &HashMap<String, serde_json::Value>, t: f64) -> f64 {
    let low = get_f(params, "low_value", 0.0);
    let high = get_f(params, "high_value", 1.0);
    let period = get_f(params, "step_period_sec", 60.0);
    let phase = t % (period * 2.0);
    if phase < period { high } else { low }
}

fn constant(params: &HashMap<String, serde_json::Value>) -> f64 {
    get_f(params, "value", 0.0)
}

fn square_wave(params: &HashMap<String, serde_json::Value>, t: f64) -> f64 {
    let high = get_f(params, "high_value", 1.0);
    let low = get_f(params, "low_value", 0.0);
    let period = get_f(params, "period_sec", 60.0);
    let duty_pct = get_f(params, "duty_pct", 50.0);
    let phase = t % period;
    let on_time = period * (duty_pct / 100.0);
    if phase < on_time { high } else { low }
}

/// `data_type` of a simulation that gives every register a waveform of its
/// own: `params` maps a register name to a [`register_value`] spec. Its
/// waveforms run on the wall clock (Unix seconds), not on the time since the
/// poller started, so a batch program is at the same step after a restart, on
/// the standby of a pair and in every client. Industry templates use it
/// (docs/templates.md).
pub const REGISTERS_SIM: &str = "registers";

/// The value of one register of a [`REGISTERS_SIM`] simulation at Unix time
/// `t` (seconds). `spec` is an object with `wave` and its fields:
///
/// * `sequence`: a repeating program of `segments`, each `[seconds, from,
///   to]` (a ramp; `from == to` holds) or `{d, from, to, ease}` with `ease`
///   `linear` (default) or `exp` (a first-order approach, like a cooling
///   curve). `phase` shifts the program (seconds), `vary` adds a fixed
///   offset per cycle, the same for the whole cycle and different from cycle
///   to cycle (a batch's yield), within ±`vary`; two registers with the same
///   `seed` and phase get the same draw (a negative `vary` mirrors it). With
///   `scale: true` the variation is a fraction of the value instead (±`vary`
///   × value), so a value that is 0 stays 0.
/// * `count`: completed cycles of `period` seconds since `epoch` (Unix s),
///   shifted by `phase`, plus `start` (a batch number). With `marks`
///   (offsets in the period, seconds) it moves on at each mark instead, so a
///   cycle can hold several runs (a CIP station's runs of a schedule).
/// * `counter`: a meter reading, `start + rate_per_hour × hours since epoch`.
/// * `constant`, `sinusoidal`, `square_wave`, `step`, `random_walk`: as the
///   whole-device types, with their fields; `phase` shifts them too.
///
/// Every wave takes `noise` (absolute, ±) and `min`/`max` clamps. An unknown
/// wave reads 0.
pub fn register_value(spec: &serde_json::Value, t: f64) -> f64 {
    let num = |key: &str, default: f64| spec.get(key).and_then(|v| v.as_f64()).unwrap_or(default);
    let wave = spec
        .get("wave")
        .and_then(|v| v.as_str())
        .unwrap_or("constant");
    let phase = num("phase", 0.0);
    let epoch = num("epoch", 0.0);
    let value = match wave {
        "sequence" => sequence_value(spec, t + phase),
        "count" => {
            let period = num("period", 60.0).max(1.0);
            let x = t - epoch + phase;
            let n = (x / period).floor().max(0.0);
            // `marks`: offsets in the period where the count moves on (several
            // runs a cycle); without them it moves on once, at the start.
            let marks: Vec<f64> = spec
                .get("marks")
                .and_then(|m| m.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
                .unwrap_or_default();
            if marks.is_empty() || x < 0.0 {
                num("start", 0.0) + n
            } else {
                let rem = x - n * period;
                let done = marks.iter().filter(|&&m| m <= rem).count() as f64;
                num("start", 0.0) + n * marks.len() as f64 + done
            }
        }
        "counter" => {
            num("start", 0.0) + num("rate_per_hour", 0.0) * ((t - epoch).max(0.0) / 3600.0)
        }
        other => {
            let params = spec
                .as_object()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            generate_value(
                &SimConfig {
                    data_type: other.to_string(),
                    params,
                },
                t + phase,
            )
        }
    };
    let noise = num("noise", 0.0);
    let value = if noise > 0.0 {
        value + rand::Rng::random_range(&mut rand::rng(), -noise..noise)
    } else {
        value
    };
    let lo = num("min", f64::NEG_INFINITY);
    let hi = num("max", f64::INFINITY);
    if lo <= hi { value.clamp(lo, hi) } else { value }
}

/// A number of a [`REGISTERS_SIM`] spec that follows other tags: an object
/// `{"tag": "internal/rcp_final_temp", "or": 20.5}` (the tag's value) or
/// `{"expr": "{internal/rcp_feed_tph} * 0.95", "or": 23.8}` (an expression of
/// tag refs, as in calculated tags). `or` is used while a tag has no value or
/// the expression fails. A recipe loaded into internal tags so moves the
/// simulated plant: a new final temperature bends the cooling curve from the
/// next poll on. Durations can be bound too, but a waveform runs on the wall
/// clock, so a new duration moves the program to another point of its cycle.
fn binding(v: &serde_json::Value) -> Option<(&serde_json::Value, f64)> {
    let m = v.as_object()?;
    if m.contains_key("wave") {
        return None;
    }
    let or = m.get("or").and_then(|x| x.as_f64()).unwrap_or(0.0);
    if let Some(t) = m.get("tag").filter(|t| t.is_string()) {
        return Some((t, or));
    }
    m.get("expr").filter(|e| e.is_string()).map(|e| (e, or))
}

/// The tag refs a spec's bindings read (see [`resolve_bindings`]).
pub fn binding_refs(spec: &serde_json::Value, out: &mut Vec<String>) {
    if let Some((b, _)) = binding(spec) {
        let s = b.as_str().unwrap_or_default();
        if spec.get("tag").is_some() {
            out.push(s.to_string());
        } else {
            let mut rest = s;
            while let Some(i) = rest.find('{') {
                let Some(j) = rest[i..].find('}') else { break };
                out.push(rest[i + 1..i + j].trim().to_string());
                rest = &rest[i + j + 1..];
            }
        }
        return;
    }
    match spec {
        serde_json::Value::Array(a) => a.iter().for_each(|x| binding_refs(x, out)),
        serde_json::Value::Object(m) => m.values().for_each(|x| binding_refs(x, out)),
        _ => {}
    }
}

/// `spec` with every binding replaced by its number, from `values` (tag ref →
/// value). `None` when the spec has no binding (use it as it is).
pub fn resolve_bindings(
    spec: &serde_json::Value,
    values: &HashMap<String, f64>,
) -> Option<serde_json::Value> {
    fn walk(
        v: &serde_json::Value,
        values: &HashMap<String, f64>,
        hit: &mut bool,
    ) -> serde_json::Value {
        if let Some((b, or)) = binding(v) {
            *hit = true;
            let s = b.as_str().unwrap_or_default();
            let x = if v.get("tag").is_some() {
                values.get(s).copied()
            } else {
                crate::expression::evaluate(s, values).ok()
            };
            let x = x.filter(|x| x.is_finite()).unwrap_or(or);
            return serde_json::json!(x);
        }
        match v {
            serde_json::Value::Array(a) => {
                serde_json::Value::Array(a.iter().map(|x| walk(x, values, hit)).collect())
            }
            serde_json::Value::Object(m) => serde_json::Value::Object(
                m.iter()
                    .map(|(k, x)| (k.clone(), walk(x, values, hit)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    let mut hit = false;
    let out = walk(spec, values, &mut hit);
    hit.then_some(out)
}

/// Unix time in seconds, the clock of [`REGISTERS_SIM`] waveforms.
pub fn wall_clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// One segment of a `sequence`: duration (s), start and end value, easing.
fn segment(v: &serde_json::Value) -> Option<(f64, f64, f64, bool)> {
    if let Some(a) = v.as_array() {
        let d = a.first()?.as_f64()?;
        let from = a.get(1)?.as_f64()?;
        let to = a.get(2).and_then(|x| x.as_f64()).unwrap_or(from);
        let exp = a.get(3).and_then(|x| x.as_str()) == Some("exp");
        return Some((d, from, to, exp));
    }
    let d = v.get("d")?.as_f64()?;
    let from = v.get("from")?.as_f64()?;
    let to = v.get("to").and_then(|x| x.as_f64()).unwrap_or(from);
    let exp = v.get("ease").and_then(|x| x.as_str()) == Some("exp");
    Some((d, from, to, exp))
}

fn sequence_value(spec: &serde_json::Value, t: f64) -> f64 {
    let segments: Vec<_> = spec
        .get("segments")
        .and_then(|s| s.as_array())
        .map(|a| a.iter().filter_map(segment).filter(|s| s.0 > 0.0).collect())
        .unwrap_or_default();
    let total: f64 = segments.iter().map(|s| s.0).sum();
    if segments.is_empty() || total <= 0.0 {
        return 0.0;
    }
    let cycle = (t / total).floor();
    let mut at = t - cycle * total;
    let mut value = segments[segments.len() - 1].2;
    for &(d, from, to, exp) in &segments {
        if at < d {
            let x = at / d;
            // exp: 95 % of the way at the end of the segment, then the
            // remainder closes so the next segment starts where this ends.
            let k = if exp {
                let e = (1.0 - (-3.0 * x).exp()) / (1.0 - (-3.0f64).exp());
                e.clamp(0.0, 1.0)
            } else {
                x
            };
            value = from + (to - from) * k;
            break;
        }
        at -= d;
    }
    let vary = spec.get("vary").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if vary != 0.0 {
        let seed = spec.get("seed").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let x = ((cycle + seed * 7.31) * 12.9898 + 78.233).sin() * 43758.5453;
        let r = x - x.floor();
        if spec.get("scale").and_then(|v| v.as_bool()) == Some(true) {
            // Proportional: zero stays zero (a tonnage before filtration).
            value *= 1.0 + (r * 2.0 - 1.0) * vary;
        } else {
            value += (r * 2.0 - 1.0) * vary;
        }
    }
    value
}

/// `data_type` of the simulation a runtime started with `simulate_devices: true`
/// gives every device that has no simulation of its own (Studio's
/// *Simulate devices*): one waveform per register, see [`device_value`].
pub const DEVICE_SIM: &str = "device";

/// The value of register number `index` of a device under [`DEVICE_SIM`] at
/// `t` seconds. Bit registers (coils, discrete inputs) toggle, each with its
/// own period; word registers follow a sine of their own period and phase
/// across 5–95 % of `range` (the tag's minimum and maximum; 0–100 when the
/// tag has none or it is empty), so warning and critical limits near the top
/// of the range are crossed and alarms can be tested.
pub fn device_value(index: usize, bit: bool, range: Option<(f64, f64)>, t: f64) -> f64 {
    let i = index as f64;
    if bit {
        let period = 20.0 + 6.0 * (index % 7) as f64;
        return if (t + 3.0 * i) % period < period / 2.0 {
            1.0
        } else {
            0.0
        };
    }
    let (min, max) = match range {
        Some((lo, hi)) if hi > lo && lo.is_finite() && hi.is_finite() => (lo, hi),
        _ => (0.0, 100.0),
    };
    let period = 40.0 + 9.0 * (index % 11) as f64;
    let phase = 0.7 * i;
    let s = (2.0 * std::f64::consts::PI * t / period + phase).sin();
    min + (max - min) * (0.5 + 0.45 * s)
}

fn apply_noise(value: f64, noise_pct: f64) -> f64 {
    if noise_pct <= 0.0 {
        return value;
    }
    let mut rng = rand::rng();
    let noise_range = value.abs() * (noise_pct / 100.0);
    let noise: f64 = rand::Rng::random_range(&mut rng, -noise_range..noise_range);
    value + noise
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(keys: &[(&str, f64)]) -> HashMap<String, serde_json::Value> {
        keys.iter()
            .map(|(k, v)| (k.to_string(), serde_json::json!(*v)))
            .collect()
    }

    #[test]
    fn device_values_stay_in_range_and_differ_per_register() {
        for t in [0.0, 7.5, 31.0, 400.0] {
            for i in 0..20 {
                let v = device_value(i, false, Some((10.0, 30.0)), t);
                assert!((10.0..=30.0).contains(&v), "{v}");
                let b = device_value(i, true, None, t);
                assert!(b == 0.0 || b == 1.0);
            }
        }
        let a = device_value(0, false, None, 5.0);
        let b = device_value(1, false, None, 5.0);
        assert_ne!(a, b);
        // An empty or inverted range falls back to 0-100.
        let v = device_value(3, false, Some((5.0, 5.0)), 12.0);
        assert!((0.0..=100.0).contains(&v));
        // The top of the range is reached (alarms near max can fire).
        let peak = (0..1000)
            .map(|k| device_value(0, false, Some((0.0, 100.0)), k as f64 * 0.1))
            .fold(f64::MIN, f64::max);
        assert!(peak > 90.0, "{peak}");
    }

    #[test]
    fn register_sequences_ramp_hold_and_repeat() {
        let spec = serde_json::json!({"wave": "sequence", "segments": [[10, 0, 10], [10, 5, 5], {"d": 20, "from": 5, "to": 0}]});
        assert_eq!(register_value(&spec, 0.0), 0.0);
        assert_eq!(register_value(&spec, 5.0), 5.0);
        assert_eq!(register_value(&spec, 15.0), 5.0);
        assert_eq!(register_value(&spec, 30.0), 2.5);
        // The program repeats every 40 s.
        assert_eq!(register_value(&spec, 45.0), register_value(&spec, 5.0));
        // phase shifts it.
        let shifted = serde_json::json!({"wave": "sequence", "segments": [[10, 0, 10], [10, 5, 5]], "phase": 10});
        assert_eq!(register_value(&shifted, 0.0), 5.0);
        // exp: most of the way early, exactly at the end at the end.
        let exp = serde_json::json!({"wave": "sequence", "segments": [[100, 70, 20, "exp"], [1, 20, 20]]});
        let mid = register_value(&exp, 50.0);
        assert!(mid < 45.0 && mid > 20.0, "{mid}");
        assert!((register_value(&exp, 99.999) - 20.0).abs() < 0.01);
        // An empty program reads 0.
        assert_eq!(
            register_value(&serde_json::json!({"wave": "sequence"}), 3.0),
            0.0
        );
    }

    #[test]
    fn register_vary_is_per_cycle_and_shared_by_seed() {
        let a = serde_json::json!({"wave": "sequence", "segments": [[100, 76, 76]], "vary": 2, "seed": 4});
        let b = serde_json::json!({"wave": "sequence", "segments": [[100, 22.8, 22.8]], "vary": 0.6, "seed": 4});
        let c = serde_json::json!({"wave": "sequence", "segments": [[100, 7.2, 7.2]], "vary": -0.6, "seed": 4});
        let mut values = std::collections::HashSet::new();
        for cycle in 0..20 {
            let t = cycle as f64 * 100.0;
            // One value for the whole cycle.
            assert_eq!(register_value(&a, t + 1.0), register_value(&a, t + 99.0));
            let ya = register_value(&a, t + 1.0);
            assert!((74.0..=78.0).contains(&ya));
            // Same draw: olein and stearin add up to the batch.
            let olein = register_value(&b, t + 1.0);
            let stearin = register_value(&c, t + 1.0);
            assert!((olein + stearin - 30.0).abs() < 1e-9, "{olein} + {stearin}");
            assert!(((ya - 76.0) / 2.0 - (olein - 22.8) / 0.6).abs() < 1e-9);
            values.insert((ya * 1000.0) as i64);
        }
        assert!(values.len() > 10, "cycles differ");
        // scale: proportional, zero stays zero.
        let olein = serde_json::json!({"wave": "sequence", "segments": [[50, 0, 0], [50, 22.8, 22.8]], "vary": 0.03, "scale": true, "seed": 4});
        for cycle in 0..20 {
            let t = cycle as f64 * 100.0;
            assert_eq!(register_value(&olein, t + 10.0), 0.0);
            let v = register_value(&olein, t + 60.0);
            assert!((22.8 * 0.97..=22.8 * 1.03).contains(&v), "{v}");
        }
    }

    #[test]
    fn register_values_can_follow_tags() {
        let spec = serde_json::json!({"wave": "sequence", "segments": [
            [10, 70, {"tag": "internal/final", "or": 20}],
            {"d": 10, "from": {"tag": "internal/final", "or": 20}, "to": {"expr": "{internal/final} - 1", "or": 19}}
        ], "noise": 0});
        let mut refs = vec![];
        binding_refs(&spec, &mut refs);
        assert_eq!(
            refs,
            vec!["internal/final", "internal/final", "internal/final"]
        );
        // No value yet: the defaults.
        let r = resolve_bindings(&spec, &HashMap::new()).unwrap();
        assert_eq!(register_value(&r, 10.0), 20.0);
        assert_eq!(register_value(&r, 19.999).round(), 19.0);
        // A recipe value moves the curve.
        let vals = HashMap::from([("internal/final".to_string(), 12.0)]);
        let r = resolve_bindings(&spec, &vals).unwrap();
        assert_eq!(register_value(&r, 10.0), 12.0);
        assert!((register_value(&r, 19.999) - 11.0).abs() < 0.01);
        // A spec with no binding is left alone; a wave object is not a binding.
        let plain = serde_json::json!({"wave": "constant", "value": 3});
        assert!(resolve_bindings(&plain, &vals).is_none());
        let classic = serde_json::json!({"wave": "sinusoidal", "center": {"tag": "internal/final", "or": 1}, "amplitude": 0, "period_sec": 60});
        let r = resolve_bindings(&classic, &vals).unwrap();
        assert_eq!(register_value(&r, 0.0), 12.0);
    }

    #[test]
    fn register_counts_counters_and_classic_waves() {
        let count = serde_json::json!({"wave": "count", "period": 60, "epoch": 600, "start": 1});
        assert_eq!(register_value(&count, 600.0), 1.0);
        assert_eq!(register_value(&count, 659.0), 1.0);
        assert_eq!(register_value(&count, 660.0), 2.0);
        assert_eq!(register_value(&count, 100.0), 1.0, "never before start");
        // Three runs a cycle: the count moves on at each mark.
        let runs = serde_json::json!({"wave": "count", "period": 100, "epoch": 0, "start": 1, "marks": [0, 30, 70]});
        assert_eq!(register_value(&runs, 0.0), 2.0);
        assert_eq!(register_value(&runs, 29.0), 2.0);
        assert_eq!(register_value(&runs, 30.0), 3.0);
        assert_eq!(register_value(&runs, 99.0), 4.0);
        assert_eq!(register_value(&runs, 100.0), 5.0);
        assert_eq!(register_value(&runs, 135.0), 6.0);
        let counter =
            serde_json::json!({"wave": "counter", "rate_per_hour": 360, "epoch": 0, "start": 10});
        assert_eq!(register_value(&counter, 3600.0), 370.0);
        assert_eq!(register_value(&counter, 7200.0), 730.0);
        let c = serde_json::json!({"wave": "constant", "value": 4});
        assert_eq!(register_value(&c, 1.0), 4.0);
        let sq = serde_json::json!({"wave": "square_wave", "period_sec": 100, "duty_pct": 10, "high_value": 1, "low_value": 0, "phase": -50});
        assert_eq!(register_value(&sq, 1_000_055.0), 1.0);
        assert_eq!(register_value(&sq, 1_000_005.0), 0.0);
        let clamped = serde_json::json!({"wave": "constant", "value": -3, "min": 0});
        assert_eq!(register_value(&clamped, 0.0), 0.0);
        assert_eq!(
            register_value(&serde_json::json!({"wave": "nope"}), 0.0),
            0.0
        );
    }

    #[test]
    fn test_constant() {
        let p = params(&[("value", 42.5)]);
        let config = SimConfig {
            data_type: "constant".into(),
            params: p,
        };
        assert_eq!(generate_value(&config, 0.0), 42.5);
        assert_eq!(generate_value(&config, 100.0), 42.5);
    }

    #[test]
    fn test_sinusoidal_zero_noise() {
        let p = params(&[
            ("amplitude", 1.0),
            ("center", 0.0),
            ("period_sec", 1.0),
            ("noise_pct", 0.0),
        ]);
        let config = SimConfig {
            data_type: "sinusoidal".into(),
            params: p,
        };
        let v = generate_value(&config, 0.0);
        assert!((v - 0.0).abs() < 0.001);
        let v = generate_value(&config, 0.25);
        assert!((v - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_step() {
        let p = params(&[
            ("low_value", 0.0),
            ("high_value", 5.0),
            ("step_period_sec", 10.0),
        ]);
        let config = SimConfig {
            data_type: "step".into(),
            params: p,
        };
        assert_eq!(generate_value(&config, 5.0), 5.0);
        assert_eq!(generate_value(&config, 15.0), 0.0);
        assert_eq!(generate_value(&config, 25.0), 5.0);
    }

    #[test]
    fn test_square_wave() {
        let p = params(&[
            ("high_value", 1.0),
            ("low_value", 0.0),
            ("period_sec", 10.0),
            ("duty_pct", 50.0),
        ]);
        let config = SimConfig {
            data_type: "square_wave".into(),
            params: p,
        };
        assert_eq!(generate_value(&config, 2.0), 1.0);
        assert_eq!(generate_value(&config, 7.0), 0.0);
    }

    #[test]
    fn test_random_walk_clamped() {
        let p = params(&[
            ("start_value", 0.0),
            ("step_size", 0.1),
            ("min", -1.0),
            ("max", 1.0),
        ]);
        let config = SimConfig {
            data_type: "random_walk".into(),
            params: p,
        };
        let v = generate_value(&config, 0.0);
        assert!(v >= -1.0 && v <= 1.0);
    }
}
