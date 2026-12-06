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
