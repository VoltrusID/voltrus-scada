//! Line 2, a PET bottle packaging line whose four machines each have a different PLC (S7-1500 filler,
//! Omron NJ capper on EtherNet/IP, Mitsubishi iQ-R labeller on Modbus at D5000, S7-1200 case packer + G120 drive).

use crate::util::{Vals, b, gauss, pmax, pmin, pmod, round_int, wib_secs_of_day};

pub struct Machine {
    pub key: &'static str,
    pub label: &'static str,
    /// PLC and protocol, as the screen shows them
    pub plc: &'static str,
    pub proto: &'static str,
    /// rated speed (bottles/min), reject rate, A and P the shift starts with
    pub rated: f64,
    pub rej: f64,
    pub a0: f64,
    pub p0: f64,
    /// period s, duration s, offset s, stop code
    pub fault: (f64, f64, f64, u32),
}

pub const MACHINES: [Machine; 4] = [
    Machine { key: "m1", label: "M1 Filler", plc: "Siemens S7-1500 · CPU 1515-2 PN", proto: "S7 ISO-on-TCP · DB1",
        rated: 300.0, rej: 0.003, a0: 0.91, p0: 0.94, fault: (660.0, 35.0, 300.0, 31) },
    Machine { key: "m2", label: "M2 Capper", plc: "Omron NJ501-1300", proto: "EtherNet/IP · CIP tags",
        rated: 330.0, rej: 0.005, a0: 0.93, p0: 0.92, fault: (480.0, 40.0, 120.0, 32) },
    Machine { key: "m3", label: "M3 Labeller", plc: "Mitsubishi iQ-R · R04ENCPU", proto: "Modbus TCP · D5000",
        rated: 330.0, rej: 0.008, a0: 0.88, p0: 0.93, fault: (360.0, 55.0, 200.0, 32) },
    Machine { key: "m4", label: "M4 Case packer", plc: "Siemens S7-1200 · CPU 1214C", proto: "S7 ISO-on-TCP · DB1",
        rated: 336.0, rej: 0.002, a0: 0.90, p0: 0.92, fault: (540.0, 45.0, 420.0, 31) },
];
const BOTTLES_PER_CASE: f64 = 24.0;
const BUFFER: [f64; 3] = [150.0, 150.0, 300.0];
const SHIFT_PLAN: f64 = 8.0 * 60.0 * 300.0 * 0.85;

pub const COMMON: [&str; 12] = ["run", "fault", "code", "speed", "cycle", "good", "rej", "oee", "avail", "perf", "qual", "down"];

/// The line's value keys in order, from the tag tables (tags.rs).
pub fn meta_keys() -> Vec<String> {
    crate::tags::line_tags().into_iter().map(|t| t.key).collect()
}

/// Type by key suffix: everything not listed is REAL.
fn suffix_type(key: &str) -> &'static str {
    match key.split_once('_').map(|x| x.1).unwrap_or("") {
        "run" | "fault" => "bool",
        "code" => "int",
        "good" | "rej" => "dint",
        _ => "real",
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum S7Type {
    Bool { byte: usize, bit: u8 },
    Int(usize),
    Dint(usize),
    Real(usize),
}

/// S7 DB layout: each BOOL in its own byte, then INT/DINT/REAL in order, word-aligned.
pub fn s7_layout(keys: &[String], start: usize) -> Vec<(String, S7Type)> {
    let mut out = Vec::new();
    let mut off = start;
    for k in keys {
        if k.ends_with("_run") || k.ends_with("_fault") {
            out.push((k.clone(), S7Type::Bool { byte: off, bit: 0 }));
            off += 1;
        }
    }
    off += off % 2;
    for k in keys {
        if k.ends_with("_run") || k.ends_with("_fault") {
            continue;
        }
        let t = if k.starts_with("line") || k.starts_with("dt_") { "real" } else { suffix_type(k) };
        match t {
            "int" => {
                out.push((k.clone(), S7Type::Int(off)));
                off += 2;
            }
            "dint" => {
                out.push((k.clone(), S7Type::Dint(off)));
                off += 4;
            }
            _ => {
                out.push((k.clone(), S7Type::Real(off)));
                off += 4;
            }
        }
    }
    out
}

/// {db number: layout}
pub type S7Layout = Vec<(u16, Vec<(String, S7Type)>)>;

pub fn s7_filler() -> S7Layout {
    let mut keys: Vec<String> = COMMON.iter().map(|s| format!("m1_{s}")).collect();
    keys.extend(
        ["m1_bowl", "m1_temp", "line_oee", "line_output", "line_plan", "line_rate", "dt_jam", "dt_material", "dt_flow",
            "dt_other"]
            .iter()
            .map(|s| s.to_string()),
    );
    vec![(1, s7_layout(&keys, 0))]
}

pub fn s7_packer() -> S7Layout {
    let m4: Vec<String> = COMMON.iter().map(|s| format!("m4_{s}")).collect();
    let g120: Vec<String> = ["g120_run", "g120_fault", "g120_hz", "g120_rpm", "g120_amp", "g120_torque", "g120_kw"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    vec![(1, s7_layout(&m4, 0)), (20, s7_layout(&g120, 100))]
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CipType {
    Bool,
    Int,
    Dint,
    Real,
}

/// Omron NJ: CIP symbolic name -> (key, type).
pub fn enip_tags() -> Vec<(String, String, CipType)> {
    let name = |s: &str| match s {
        "run" => "Running",
        "fault" => "Fault",
        "code" => "StopCode",
        "speed" => "Speed_bpm",
        "cycle" => "CycleTime_ms",
        "good" => "GoodCount",
        "rej" => "RejectCount",
        "oee" => "OEE",
        "avail" => "Availability",
        "perf" => "Performance",
        "qual" => "Quality",
        "down" => "Downtime_min",
        _ => "CapTorque_Ncm",
    };
    COMMON
        .iter()
        .copied()
        .chain(["torque"])
        .map(|s| {
            let key = format!("m2_{s}");
            let t = match suffix_type(&key) {
                "bool" => CipType::Bool,
                "int" => CipType::Int,
                "dint" => CipType::Dint,
                _ => CipType::Real,
            };
            (format!("Capper_{}", name(s)), key, t)
        })
        .collect()
}

pub const MELSEC_BASE: u16 = 5000;

/// Mitsubishi iQ-R: (D register, key, is int32, scale); 32-bit values low word first.
pub fn melsec() -> Vec<(u16, &'static str, bool, f64)> {
    let mut out = Vec::new();
    let mut a = MELSEC_BASE;
    for (k, dw, sc) in [("m3_run", false, 1.0), ("m3_fault", false, 1.0), ("m3_code", false, 1.0), ("m3_speed", false, 1.0),
        ("m3_cycle", false, 1.0), ("m3_good", true, 1.0), ("m3_rej", true, 1.0), ("m3_oee", false, 0.1),
        ("m3_avail", false, 0.1), ("m3_perf", false, 0.1), ("m3_qual", false, 0.1), ("m3_down", false, 0.1),
        ("m3_stock", false, 1.0)]
    {
        out.push((a, k, dw, sc));
        a += if dw { 2 } else { 1 };
    }
    out
}

pub fn melsec_words(map: &[(u16, &'static str, bool, f64)], v: &Vals) -> Vec<(u16, u16)> {
    let mut words = Vec::new();
    for &(addr, k, dw, sc) in map {
        let raw = round_int(v.g(k) / sc);
        if dw {
            let raw = (raw as u64) & 0xFFFF_FFFF;
            words.push((addr, (raw & 0xFFFF) as u16));
            words.push((addr + 1, (raw >> 16) as u16));
        } else {
            words.push((addr, (raw & 0xFFFF) as u16));
        }
    }
    words
}

/// Seconds since the current shift started (06:00, 14:00, 22:00 WIB).
fn shift_start_elapsed() -> f64 {
    (wib_secs_of_day() - 6 * 3600).rem_euclid(8 * 3600) as f64
}

#[derive(Clone, Copy, Default)]
struct Acc {
    run_s: f64,
    total: f64,
    rej: f64,
    down_s: f64,
}

pub struct Line {
    pub v: Vals,
    pub t: f64,
    buf: [f64; 3],
    m: [Acc; 4],
    /// dt_jam, dt_material, dt_flow, dt_other
    code_min: [f64; 4],
    elapsed: f64,
}

const CODE_KEYS: [&str; 4] = ["dt_jam", "dt_material", "dt_flow", "dt_other"];

impl Line {
    pub fn new() -> Self {
        let keys = meta_keys();
        let mut l = Line {
            v: Vals::with_keys(keys.iter().map(|s| s.as_str())),
            t: 0.0,
            buf: BUFFER.map(|b| b * 0.5),
            m: [Acc::default(); 4],
            code_min: [0.0; 4],
            elapsed: 0.0,
        };
        l.start_shift(shift_start_elapsed());
        for (k, x) in [("m1_bowl", 62.0), ("m1_temp", 21.5), ("m2_torque", 185.0), ("m3_stock", 71.0)] {
            l.v.s(k, x);
        }
        l
    }

    fn start_shift(&mut self, elapsed: f64) {
        self.elapsed = elapsed;
        for (i, mc) in MACHINES.iter().enumerate() {
            let run = elapsed * mc.a0;
            let total = run * mc.rated / 60.0 * mc.p0 / if mc.key == "m4" { BOTTLES_PER_CASE } else { 1.0 };
            self.m[i] = Acc { run_s: run, total, rej: total * mc.rej, down_s: elapsed - run };
        }
        let down = self.m.iter().fold(0.0, |s, m| s + m.down_s) / 60.0;
        self.code_min = [down * 0.31, down * 0.38, down * 0.24, down * 0.07];
    }

    pub fn step(&mut self, dt: f64) {
        self.t += dt;
        let t = self.t;
        let new_elapsed = shift_start_elapsed();
        if new_elapsed < self.elapsed - 60.0 {
            self.start_shift(0.0);
        }
        self.elapsed = new_elapsed;
        let n = MACHINES.len();
        let mut flows = [0.0; 4];
        for (i, mc) in MACHINES.iter().enumerate() {
            let (period, dur, off, code) = mc.fault;
            let k = mc.key;
            let faulted = pmod(t - off, period) < dur && t > off;
            let infeed = if i > 0 { self.buf[i - 1] } else { f64::INFINITY };
            let outfeed_full = i < n - 1 && self.buf[i] >= BUFFER[i] * 0.98;
            let starved = infeed < 1.0;
            let state: u32 = if faulted {
                code
            } else if starved {
                10
            } else if outfeed_full {
                20
            } else {
                0
            };
            let fill = if i == 0 { 1.0 } else { self.buf[i - 1] / BUFFER[i - 1] };
            let speed = if state != 0 {
                0.0
            } else {
                mc.rated * mc.p0 * (if i == 0 { 1.0 } else { pmin(1.0, 0.35 + 1.3 * fill) }) * (1.0 + gauss(0.004))
            };
            let mut bottles = speed / 60.0 * dt;
            if i > 0 {
                bottles = pmin(bottles, self.buf[i - 1]);
                self.buf[i - 1] -= bottles;
            }
            if i < n - 1 {
                self.buf[i] += bottles;
            }
            flows[i] = bottles;
            let per = if k == "m4" { BOTTLES_PER_CASE } else { 1.0 };
            let m = &mut self.m[i];
            if state == 0 {
                m.run_s += dt;
            } else {
                m.down_s += dt;
                let bucket = match state {
                    31 => 0,
                    32 => 1,
                    10 | 20 => 2,
                    _ => 3,
                };
                self.code_min[bucket] += dt / 60.0;
            }
            m.total += bottles / per;
            m.rej += bottles / per * mc.rej;
            let planned = pmax(1.0, self.elapsed);
            let a = pmin(1.0, m.run_s / planned);
            let p = pmin(1.0, m.total * per * 60.0 / mc.rated / pmax(1.0, m.run_s));
            let q = 1.0 - m.rej / pmax(1.0, m.total);
            let (good, rej, down) = ((m.total - m.rej).trunc(), m.rej.trunc(), m.down_s / 60.0);
            let v = &mut self.v;
            let key = |s: &str| format!("{k}_{s}");
            v.s(&key("run"), b(state == 0));
            v.s(&key("fault"), b(matches!(state, 31 | 32 | 41)));
            v.s(&key("code"), state as f64);
            v.s(&key("speed"), speed / per);
            let cycle = if speed > 1.0 {
                if k == "m4" { 60.0 / (speed / per) } else { 60000.0 / speed }
            } else {
                0.0
            };
            v.s(&key("cycle"), cycle);
            v.s(&key("good"), good);
            v.s(&key("rej"), rej);
            v.s(&key("avail"), a * 100.0);
            v.s(&key("perf"), p * 100.0);
            v.s(&key("qual"), q * 100.0);
            v.s(&key("oee"), a * p * q * 100.0);
            v.s(&key("down"), down);
        }
        let v = &mut self.v;
        let bump = if v.g("m1_run") != 0.0 && pmod(t, 97.0) < 1.0 { 4.0 } else { 0.0 };
        let bowl = v.g("m1_bowl");
        v.s("m1_bowl", pmax(20.0, pmin(90.0, bowl + (62.0 - bowl) * 0.05 * dt + gauss(0.3) - bump)));
        v.s("m1_temp", 21.5 + 0.8 * (t / 400.0).sin() + gauss(0.03));
        let wear = pmod(t - 120.0, 480.0) / 480.0;
        v.s("m2_torque", if v.g("m2_run") != 0.0 { 180.0 + 55.0 * wear + gauss(3.0) } else { 0.0 });
        if v.g("m3_run") != 0.0 {
            v.add("m3_stock", -(0.012 * dt));
        }
        if v.g("m3_code") == 32.0 {
            v.s("m3_stock", 100.0);
        }
        v.s("m3_stock", pmax(0.0, v.g("m3_stock")));
        let conv = v.g("m3_run") != 0.0 || v.g("m4_run") != 0.0;
        let hz_target = if conv { 32.0 + 14.0 * self.buf[2] / BUFFER[2] } else { 0.0 };
        let hz = v.g("g120_hz");
        let hz = hz + (hz_target - hz) * pmin(1.0, 0.8 * dt);
        v.s("g120_hz", hz);
        let run = b(hz > 1.0);
        v.s("g120_run", run);
        v.s("g120_rpm", hz * 28.8);
        let load = 0.55 + 0.35 * self.buf[2] / BUFFER[2];
        v.s("g120_torque", load * 100.0 * run + gauss(0.5) * run);
        v.s("g120_kw", 2.2 * load * hz / 50.0);
        v.s("g120_amp", (2.1 + 4.3 * load) * run + gauss(0.02) * run);
        let out = v.g("m4_good") * BOTTLES_PER_CASE;
        v.s("line_output", out);
        v.s("line_plan", SHIFT_PLAN);
        v.s("line_rate", flows[n - 1] / dt * 60.0);
        let ideal = pmax(1.0, self.elapsed) * 300.0 / 60.0;
        v.s("line_oee", pmin(100.0, out / ideal * 100.0));
        for (k, x) in CODE_KEYS.iter().zip(self.code_min) {
            v.s(k, x);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts() {
        // The filler DB1 starts with the two BOOLs, then m1_code as INT at DBW2.
        let f = &s7_filler()[0].1;
        assert_eq!(f[0], ("m1_run".into(), S7Type::Bool { byte: 0, bit: 0 }));
        assert_eq!(f[2], ("m1_code".into(), S7Type::Int(2)));
        assert_eq!(f[3], ("m1_speed".into(), S7Type::Real(4)));
        let p = s7_packer();
        assert_eq!(p[1].1[0], ("g120_run".into(), S7Type::Bool { byte: 100, bit: 0 }));
        assert_eq!(p[1].1[2], ("g120_hz".into(), S7Type::Real(102)));
        let m = melsec();
        assert_eq!(m[5], (5005, "m3_good", true, 1.0));
        assert_eq!(m[7].0, 5009);
        assert_eq!(enip_tags()[2], ("Capper_StopCode".into(), "m2_code".into(), CipType::Int));
    }
}
