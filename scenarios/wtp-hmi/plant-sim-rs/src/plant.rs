//! Port of plant-sim.py's `Plant`: the water treatment plant model, plus the register map that serves it, the four
//! vertical sites, the Victron GX unit IDs and the Mitsubishi labeller on one Modbus port.

use std::collections::HashMap;

use crate::line::{self, Line};
use crate::util::{Vals, clamp, gauss as n, pmax, pmin, pmod, truthy};
use crate::verticals::{self, Device, GxDevice, Verticals};

pub const TAGS: [&str; 47] = [
    // Intake
    "intake_flow", "raw_tank_level", "p101a_run", "p101b_run", "p101b_fault", "xv101_open", "raw_turbidity", "raw_ph",
    // Coagulation / flocculation / clarification
    "coag_dose", "coag_pump_run", "coag_tank_level", "flash_mixer_run", "floc_speed", "clarifier_turbidity", "sludge_pump_run",
    // Filtration
    "filter1_headloss", "filter2_headloss", "filter3_headloss", "filter1_turbidity", "filter2_turbidity", "filter3_turbidity",
    "filter1_backwash", "filter2_backwash", "filter3_backwash", "backwash_pump_run", "air_blower_run", "filtered_flow",
    "fcv201_pos",
    // Disinfection / clearwell / distribution
    "cl2_dose", "cl2_pump_run", "clearwell_level", "chlorine_residual", "treated_ph", "treated_turbidity", "p301a_run",
    "p301b_run", "p301c_run", "p301a_speed", "distribution_pressure", "output_flow",
    // Electrical
    "power_kw", "energy_kwh", "bus_voltage", "power_factor",
    // Added later; kept at the end so earlier addresses stay put
    "flash_mix_level", "clarifier_rake_run", "cl2_dose_sp",
];
const WRITABLE: [&str; 14] = ["clarifier_rake_run", "p101a_run", "p101b_run", "xv101_open", "coag_pump_run",
    "flash_mixer_run", "sludge_pump_run", "cl2_pump_run", "p301a_run", "p301b_run", "p301c_run", "air_blower_run",
    "backwash_pump_run", "fcv201_pos"];
/// Setpoint -> (low, high) clamp the PLC applies to a write.
const SETPOINTS: [(&str, f64, f64); 1] = [("cl2_dose_sp", 0.0, 5.0)];

pub const DT: f64 = 0.5;
const FAULT_PERIOD: f64 = 300.0;
const FAULT_LEN: f64 = 110.0;

pub struct Plant {
    pub v: Vals,
    manual: HashMap<&'static str, f64>,
    backwash_left: [f64; 3],
    pub vert: Verticals,
    pub line: Line,
    pub devices: Vec<Device>,
    gx: Vec<GxDevice>,
    melsec: Vec<(u16, &'static str, bool, f64)>,
}

impl Plant {
    pub fn new() -> Self {
        let devices = verticals::devices();
        let gx = verticals::gx_devices();
        let mut v = Vals::with_keys(TAGS);
        for (k, x) in [("raw_tank_level", 58.0), ("coag_tank_level", 71.0), ("clearwell_level", 64.0), ("xv101_open", 1.0),
            ("filter1_headloss", 0.9), ("filter2_headloss", 2.25), ("filter3_headloss", 1.5), ("energy_kwh", 184_220.0),
            ("fcv201_pos", 46.0), ("p301a_speed", 48.5), ("chlorine_residual", 1.15), ("cl2_dose_sp", 1.7)]
        {
            v.s(k, x);
        }
        Plant {
            v,
            manual: HashMap::new(),
            backwash_left: [0.0; 3],
            vert: Verticals::new(&devices, &gx),
            line: Line::new(),
            devices,
            gx,
            melsec: line::melsec(),
        }
    }

    fn cmd(&self, name: &str, auto: f64) -> f64 {
        self.manual.get(name).copied().unwrap_or(auto)
    }

    pub fn write(&mut self, idx: usize, value: f64) {
        let name = TAGS[idx];
        if let Some((_, lo, hi)) = SETPOINTS.iter().find(|s| s.0 == name) {
            if value.is_finite() {
                self.v.s(name, clamp(value, *lo, *hi));
            }
        } else if WRITABLE.contains(&name) {
            self.manual.insert(name, value);
        }
    }

    /// One model step; `t` is seconds since the simulator started (plant-sim.py's `time.monotonic() - t0`).
    pub fn step(&mut self, t: f64) {
        let dt = DT;
        let c = |p: &Plant, name: &str, auto: f64| p.cmd(name, auto);

        let set = |p: &mut Plant, k: &str, x: f64| p.v.s(k, x);
        let g = |p: &Plant, k: &str| p.v.g(k);

        set(self, "raw_turbidity", 14.0 + 7.0 * (t / 260.0).sin() + n(0.3));
        set(self, "raw_ph", 7.35 + 0.15 * (t / 400.0).sin() + n(0.01));

        // Intake
        let phase = pmod(t - 25.0, FAULT_PERIOD);
        let fault = if t > 25.0 && phase < FAULT_LEN { 1.0 } else { 0.0 };
        set(self, "p101b_fault", fault);
        let valve = c(self, "xv101_open", 1.0);
        set(self, "xv101_open", valve);
        let a = c(self, "p101a_run", 1.0);
        set(self, "p101a_run", a);
        let lvl = g(self, "raw_tank_level");
        let lead_needs_help = lvl < 45.0 || (truthy(g(self, "p101b_run")) && lvl < 62.0);
        let bv = if fault != 0.0 { 0.0 } else { c(self, "p101b_run", if lead_needs_help { 1.0 } else { 0.0 }) };
        set(self, "p101b_run", bv);
        let pumps = g(self, "p101a_run") + g(self, "p101b_run");
        set(self, "intake_flow", pmax(0.0, (1180.0 * pumps + n(8.0)) * valve));

        let treat = pmax(0.0, 1500.0 + 45.0 * (g(self, "raw_tank_level") - 55.0));
        let lvl = clamp(g(self, "raw_tank_level") + (g(self, "intake_flow") - treat) / 2400.0 * dt * 0.25, 3.0, 99.0);
        set(self, "raw_tank_level", lvl);

        // Chemistry
        let x = c(self, "coag_pump_run", if treat > 50.0 { 1.0 } else { 0.0 });
        set(self, "coag_pump_run", x);
        let x = (16.0 + 0.65 * g(self, "raw_turbidity") + n(0.2)) * g(self, "coag_pump_run");
        set(self, "coag_dose", x);
        let x = clamp(g(self, "coag_tank_level") - 0.004 * g(self, "coag_pump_run") * dt, 8.0, 100.0);
        set(self, "coag_tank_level", x);
        if g(self, "coag_tank_level") < 12.0 {
            set(self, "coag_tank_level", 92.0);
        }
        let x = c(self, "flash_mixer_run", 1.0);
        set(self, "flash_mixer_run", x);
        set(self, "flash_mix_level", 78.0 + 0.004 * (treat - 1600.0) + 1.5 * (t / 40.0).sin() + n(0.2));
        let x = c(self, "clarifier_rake_run", 1.0);
        set(self, "clarifier_rake_run", x);
        set(self, "floc_speed", 4.2 + 0.4 * (t / 90.0).sin() + n(0.03));
        let dosed = truthy(g(self, "coag_pump_run")) && truthy(g(self, "flash_mixer_run"));
        let x = pmax(0.2, g(self, "raw_turbidity") * (if dosed { 0.11 } else { 0.55 }) + n(0.08));
        set(self, "clarifier_turbidity", x);
        let x = c(self, "sludge_pump_run", if pmod(t, 180.0) < 50.0 { 1.0 } else { 0.0 });
        set(self, "sludge_pump_run", x);

        // Filtration
        let mut washing = false;
        for i in 0..3 {
            let hl = format!("filter{}_headloss", i + 1);
            let bw = format!("filter{}_backwash", i + 1);
            if self.backwash_left[i] > 0.0 {
                self.backwash_left[i] -= dt;
                let x = pmax(0.35, g(self, &hl) - 0.03 * dt);
                set(self, &hl, x);
                set(self, &bw, 1.0);
                washing = true;
            } else {
                set(self, &bw, 0.0);
                let x = g(self, &hl) + 0.0042 * dt * (1.0 + 0.25 * i as f64);
                set(self, &hl, x);
                if g(self, &hl) > 2.45 && !washing && self.backwash_left.iter().all(|b| *b <= 0.0) {
                    self.backwash_left[i] = 75.0;
                }
            }
            let turb = 0.06 + 0.07 * g(self, &hl) + g(self, "clarifier_turbidity") * 0.02;
            let x = if truthy(g(self, &bw)) { 0.0 } else { pmax(0.02, turb + n(0.005)) };
            set(self, &format!("filter{}_turbidity", i + 1), x);
        }
        let x = c(self, "backwash_pump_run", if washing { 1.0 } else { 0.0 });
        set(self, "backwash_pump_run", x);
        let air = washing && self.backwash_left.iter().any(|b| 15.0 < *b && *b < 75.0);
        let x = c(self, "air_blower_run", if air { 1.0 } else { 0.0 });
        set(self, "air_blower_run", x);
        let online = 3 - self.backwash_left.iter().filter(|b| **b > 0.0).count() as i64;
        set(self, "filtered_flow", pmax(0.0, treat * online as f64 / 3.0 * 0.985 + n(6.0)));
        let x = clamp(c(self, "fcv201_pos", 30.0 + 0.012 * g(self, "filtered_flow")), 0.0, 100.0);
        set(self, "fcv201_pos", x);

        // Distribution
        let demand = (1230.0 + 260.0 * (t / 220.0).sin() + n(10.0))
            * if g(self, "clearwell_level") < 25.0 { 0.6 } else { 1.0 };
        let x = c(self, "p301a_run", 1.0);
        set(self, "p301a_run", x);
        let x = c(self, "p301b_run", if demand > 1150.0 || g(self, "clearwell_level") > 80.0 { 1.0 } else { 0.0 });
        set(self, "p301b_run", x);
        let x = c(self, "p301c_run", 0.0);
        set(self, "p301c_run", x);
        let hl_pumps = g(self, "p301a_run") + g(self, "p301b_run") + g(self, "p301c_run");
        let x = if truthy(hl_pumps) { pmin(demand, 1050.0 * hl_pumps) + n(5.0) } else { 0.0 };
        set(self, "output_flow", x);
        let x = clamp(
            g(self, "clearwell_level") + (g(self, "filtered_flow") - g(self, "output_flow")) / 3000.0 * dt * 0.2,
            2.0,
            99.5,
        );
        set(self, "clearwell_level", x);
        let x = (44.0 + 4.0 * (t / 220.0).sin() + n(0.1)) * g(self, "p301a_run");
        set(self, "p301a_speed", x);
        let x = if truthy(hl_pumps) {
            pmax(0.0, 1.1 + 1.55 * hl_pumps - 0.00025 * g(self, "output_flow") + n(0.03))
        } else {
            0.4
        };
        set(self, "distribution_pressure", x);

        let x = c(self, "cl2_pump_run", 1.0);
        set(self, "cl2_pump_run", x);
        let x = (g(self, "cl2_dose_sp") + 0.1 * (t / 150.0).sin() + n(0.02)) * g(self, "cl2_pump_run");
        set(self, "cl2_dose", x);
        let target = 1.15 * g(self, "cl2_dose") / 1.7;
        let x = g(self, "chlorine_residual") + (target - g(self, "chlorine_residual")) * 0.01 * dt;
        set(self, "chlorine_residual", x);
        set(self, "treated_ph", 7.6 + 0.08 * (t / 300.0).sin() + n(0.01));
        let sum = [1, 2, 3].iter().fold(0.0, |s, i| s + g(self, &format!("filter{i}_turbidity")));
        set(self, "treated_turbidity", sum / (online.max(1) as f64) * 0.8);

        // Electrical
        let kw = 75.0 * pumps
            + 110.0 * hl_pumps * (0.8 + 0.2 * g(self, "p301a_speed") / 50.0)
            + 22.0 * g(self, "backwash_pump_run")
            + 30.0 * g(self, "air_blower_run")
            + 7.5 * g(self, "flash_mixer_run")
            + 4.0 * g(self, "sludge_pump_run")
            + 38.0;
        set(self, "power_kw", kw + n(2.0));
        let x = g(self, "energy_kwh") + g(self, "power_kw") * dt / 3600.0 * 60.0;
        set(self, "energy_kwh", x);
        set(self, "bus_voltage", 400.0 + 3.0 * (t / 50.0).sin() + n(0.4));
        set(self, "power_factor", 0.93 + 0.02 * (t / 120.0).sin() + n(0.002));

        self.vert.step(dt);
        self.line.step(dt);
    }

    /// Words for a read that falls inside one block, else None (plant-sim.py `Plant.read`).
    pub fn read(&self, addr: u16, qty: u16, unit: u8) -> Option<Vec<u16>> {
        let victron = matches!(unit, 100 | 225 | 227);
        let addr = addr as u32;
        let qty = qty as u32;
        let sources = [
            verticals::gx_words(&self.gx, unit, &self.vert.v),
            if victron { None } else { Some(line::melsec_words(&self.melsec, &self.line.v)) },
        ];
        for words in sources.into_iter().flatten() {
            if words.is_empty() {
                continue;
            }
            let lo = words.iter().map(|w| w.0).min().unwrap() as u32;
            let hi = words.iter().map(|w| w.0).max().unwrap() as u32;
            if lo <= addr && addr + qty - 1 <= hi {
                let map: HashMap<u16, u16> = words.into_iter().collect();
                return Some((addr..addr + qty).map(|a| map.get(&(a as u16)).copied().unwrap_or(0)).collect());
            }
            if victron {
                return None;
            }
        }
        let wtp: Vec<String> = TAGS.iter().map(|s| s.to_string()).collect();
        let blocks = std::iter::once((0u32, &wtp, &self.v))
            .chain(self.devices.iter().map(|d| (d.base as u32, &d.tags, &self.vert.v)));
        for (base, names, values) in blocks {
            if base <= addr && addr + qty <= base + 2 * names.len() as u32 {
                let first = ((addr - base) / 2) as usize;
                let last = ((addr + qty - base - 1) / 2) as usize;
                let mut words = Vec::new();
                for name in &names[first..=last] {
                    let bits = (values.g(name) as f32).to_bits();
                    words.push((bits >> 16) as u16);
                    words.push(bits as u16);
                }
                let skip = ((addr - base) % 2) as usize;
                return Some(words[skip..skip + qty as usize].to_vec());
            }
        }
        None
    }
}
