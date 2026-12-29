//! Helpers that copy Python's semantics where they differ from Rust's: `min`/`max` (first argument wins ties and
//! NaN), `round` (ties to even), `%` on floats (sign of the divisor), dict-style value maps and `random.gauss`.
//! The model was ported from Python byte for byte; these keep it on the golden fixtures (tests/golden.rs).

use std::cell::Cell;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Python `min(a, b)`.
pub fn pmin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Python `max(a, b)`.
pub fn pmax(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// `max(lo, min(hi, x))`.
pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
    pmax(lo, pmin(hi, x))
}

/// `x + clamp(target - x, -rate * dt, rate * dt)`.
pub fn ramp(x: f64, target: f64, rate: f64, dt: f64) -> f64 {
    x + clamp(target - x, -rate * dt, rate * dt)
}

/// Python `x % m` for floats with a positive divisor.
pub fn pmod(x: f64, m: f64) -> f64 {
    let r = x % m;
    if r != 0.0 && (r < 0.0) != (m < 0.0) { r + m } else { r }
}

/// Python `int(round(x))`: ties go to the even integer.
pub fn round_int(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// Python float truthiness.
pub fn truthy(x: f64) -> bool {
    x != 0.0
}

pub fn b(x: bool) -> f64 {
    if x { 1.0 } else { 0.0 }
}

/// A tag-name -> value map, like the `self.v` dicts of the Python models. Reading a key that was never set is a bug
/// in the port (Python would raise KeyError), so it panics.
#[derive(Default, Clone)]
pub struct Vals(HashMap<String, f64>);

impl Vals {
    pub fn with_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        Vals(keys.into_iter().map(|k| (k.to_string(), 0.0)).collect())
    }
    pub fn g(&self, k: &str) -> f64 {
        match self.0.get(k) {
            Some(v) => *v,
            None => panic!("no value {k}"),
        }
    }
    pub fn s(&mut self, k: &str, x: f64) {
        match self.0.get_mut(k) {
            Some(v) => *v = x,
            None => {
                self.0.insert(k.to_string(), x);
            }
        }
    }
    pub fn add(&mut self, k: &str, x: f64) {
        let v = self.g(k);
        self.s(k, v + x);
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &f64)> {
        self.0.iter()
    }
}

// ── Randomness and clocks, both switchable to fixed values for the golden tests (tests/golden.rs) ──

thread_local! {
    static RNG: Cell<u64> = Cell::new(seed());
    static SPARE: Cell<Option<f64>> = const { Cell::new(None) };
    static NOISE: Cell<bool> = const { Cell::new(true) };
    static FIXED_EPOCH: Cell<Option<f64>> = const { Cell::new(None) };
}

fn seed() -> u64 {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    (ns ^ (std::process::id() as u64).rotate_left(32)) | 1
}

/// Test mode: no noise (`gauss` returns its mean, `uniform` the middle of its range) and a fixed wall clock.
pub fn set_deterministic(epoch: f64) {
    NOISE.with(|n| n.set(false));
    FIXED_EPOCH.with(|e| e.set(Some(epoch)));
}

pub fn deterministic() -> bool {
    !NOISE.with(|n| n.get())
}

/// xorshift64*, uniform in [0, 1).
fn next_f64() -> f64 {
    RNG.with(|r| {
        let mut x = r.get();
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        r.set(x);
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    })
}

/// `random.gauss(0, sigma)` (Box-Muller).
pub fn gauss(sigma: f64) -> f64 {
    if deterministic() {
        return 0.0;
    }
    let z = SPARE.with(|s| s.take()).unwrap_or_else(|| {
        let u1 = 1.0 - next_f64();
        let u2 = next_f64();
        let r = (-2.0 * u1.ln()).sqrt();
        let th = std::f64::consts::TAU * u2;
        SPARE.with(|s| s.set(Some(r * th.sin())));
        r * th.cos()
    });
    z * sigma
}

/// `random.uniform(a, b)`.
pub fn uniform(a: f64, b: f64) -> f64 {
    if deterministic() {
        return a + (b - a) * 0.5;
    }
    a + (b - a) * next_f64()
}

/// `random.randint(a, b)`.
pub fn randint(a: u32, b: u32) -> u32 {
    if deterministic() {
        return 0x1234;
    }
    a + (next_f64() * (b - a + 1) as f64) as u32
}

/// `time.time()`.
pub fn now() -> f64 {
    FIXED_EPOCH
        .with(|e| e.get())
        .unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0))
}

/// Whole seconds since midnight WIB (UTC+7), as `time.gmtime(time.time() + 7 * 3600)` gives them.
pub fn wib_secs_of_day() -> i64 {
    ((now() + 7.0 * 3600.0).floor() as i64).rem_euclid(86_400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_semantics() {
        assert_eq!(pmod(-5.0, 300.0), 295.0);
        assert_eq!(pmod(305.0, 300.0), 5.0);
        assert_eq!(round_int(2.5), 2);
        assert_eq!(round_int(3.5), 4);
        assert_eq!(round_int(-2.5), -2);
        assert_eq!(clamp(5.0, 0.0, 1.0), 1.0);
        assert_eq!(ramp(0.0, 10.0, 2.0, 0.5), 1.0);
    }

    #[test]
    fn gauss_is_roughly_normal() {
        let n = 20_000;
        let xs: Vec<f64> = (0..n).map(|_| gauss(2.0)).collect();
        let mean = xs.iter().sum::<f64>() / n as f64;
        let var = xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n as f64;
        assert!(mean.abs() < 0.1, "{mean}");
        assert!((var.sqrt() - 2.0).abs() < 0.1, "{var}");
    }
}
