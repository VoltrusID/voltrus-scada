//! Port of verticals.py: the four vertical demo sites (solar, genset house, energy meters, booster station) in their
//! float32 blocks at 1000/2000/3000/4000, and the solar site's Victron ESS served the way a Cerbo GX does.

use std::f64::consts::PI;

use crate::util::{Vals, b, clamp, gauss as n, pmax, pmin, pmod, ramp, round_int, uniform, wib_secs_of_day};

/// brand/model, rated kW AC, MPP voltage, relative yield
pub const INVERTERS: [(&str, f64, f64, f64); 8] = [
    ("Sungrow SG110CX", 110.0, 640.0, 0.985),
    ("Sungrow SG110CX", 110.0, 645.0, 0.98),
    ("Huawei SUN2000-100KTL-M1", 100.0, 610.0, 0.975),
    ("Huawei SUN2000-100KTL-M1", 100.0, 600.0, 0.90),
    ("SMA Sunny Tripower 60", 60.0, 700.0, 0.97),
    ("SMA Sunny Tripower 60", 60.0, 705.0, 0.975),
    ("Growatt MAX 100KTL3-X LV", 100.0, 620.0, 0.97),
    ("Solis S5-GC100K", 100.0, 630.0, 0.98),
];
const DC_RATIO: f64 = 1.25;
const FEEDERS: [&str; 5] = ["f1", "f2", "f3", "f4", "f5"];
const PUMPS: [(&str, f64); 4] =
    [("Danfoss VLT FC 302", 37.0), ("Danfoss VLT FC 302", 37.0), ("ABB ACS580", 45.0), ("ABB ACS580", 45.0)];
const ESS_KWH: f64 = 61.4;

fn pv_kwp() -> f64 {
    INVERTERS.iter().fold(0.0, |s, (_, r, _, _)| s + r * DC_RATIO)
}

pub struct Device {
    pub id: &'static str,
    pub base: u16,
    pub tags: Vec<String>,
}

pub struct GxDevice {
    pub unit_id: u8,
    /// (register address, key, scale)
    pub regs: Vec<(u16, String, f64)>,
}

/// The vertical devices with their tags in declaration order (= register order), as verticals.DEVICES.
pub fn devices() -> Vec<Device> {
    let mut out = Vec::new();

    let mut t: Vec<String> = ["pv_irr", "pv_tmod", "pv_tamb", "pv_site_kw", "pv_site_kwh", "pv_pr", "pv_grid_v", "pv_grid_hz",
        "pv_export_mwh"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for i in 1..=INVERTERS.len() {
        for s in ["kw", "kwh", "vdc", "idc", "vac", "temp", "run", "fault"] {
            t.push(format!("pv_inv{i}_{s}"));
        }
    }
    out.push(Device { id: "plts_cikarang", base: 1000, tags: t });

    let mut t: Vec<String> = ["gs_m_v", "gs_m_hz", "gs_m_ok", "gs_qm", "gs_qg1", "gs_load_a_kw", "gs_g1_auto", "gs_g1_run",
        "gs_g1_v", "gs_g1_hz", "gs_g1_kw", "gs_g1_rpm", "gs_g1_oil", "gs_g1_ct", "gs_g1_fuel", "gs_g1_batt", "gs_g1_hours",
        "gs_bus_v", "gs_bus_hz", "gs_load_b_kw"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for g in [2, 3] {
        for s in ["run", "brk", "v", "hz", "kw", "share", "rpm", "oil", "ct", "fuel", "batt", "hours"] {
            t.push(format!("gs_g{g}_{s}"));
        }
    }
    t.extend(["gs_sync_slip", "gs_sync_phase", "gs_sync_dv"].iter().map(|s| s.to_string()));
    out.push(Device { id: "genset_house", base: 2000, tags: t });

    let mut t = Vec::new();
    for ph in 1..=3 {
        t.push(format!("em_in_v{ph}"));
    }
    for ph in 1..=3 {
        t.push(format!("em_in_i{ph}"));
    }
    t.extend(
        ["em_in_kw", "em_in_kvar", "em_in_pf", "em_in_hz", "em_in_thdv", "em_in_thdi", "em_in_kwh", "em_in_dmd"]
            .iter()
            .map(|s| s.to_string()),
    );
    for k in FEEDERS {
        for s in ["kw", "kwh", "pf", "i", "thdi"] {
            t.push(format!("em_{k}_{s}"));
        }
    }
    for r in 1..=2 {
        for s in ["i", "kw", "kwh", "v", "temp", "rh"] {
            t.push(format!("em_pdu{r}_{s}"));
        }
    }
    t.push("em_it_kw".into());
    t.push("em_pue".into());
    out.push(Device { id: "mdp_01", base: 3000, tags: t });

    let mut t: Vec<String> =
        ["vsd_lvl", "vsd_ps", "vsd_pd", "vsd_sp", "vsd_flow", "vsd_kw", "vsd_sec"].iter().map(|s| s.to_string()).collect();
    for p in 1..=PUMPS.len() {
        for s in ["run", "fault", "hz", "rpm", "amp", "kw", "temp", "dc", "code"] {
            t.push(format!("vsd_p{p}_{s}"));
        }
    }
    out.push(Device { id: "booster_station", base: 4000, tags: t });
    out
}

/// verticals.GX_DEVICES: unit 100 (system), 227 (VE.Bus), 225 (BMS).
pub fn gx_devices() -> Vec<GxDevice> {
    let mut sys = Vec::new();
    for ph in 1..=3u16 {
        sys.push((816 + ph, format!("vic_cons_l{ph}"), 1.0));
    }
    for ph in 1..=3u16 {
        sys.push((819 + ph, format!("vic_grid_l{ph}"), 1.0));
    }
    sys.push((826, "vic_source".into(), 1.0));
    sys.push((840, "vic_bat_v".into(), 0.1));
    sys.push((841, "vic_bat_i".into(), 0.1));
    sys.push((842, "vic_bat_w".into(), 1.0));
    sys.push((843, "vic_soc".into(), 1.0));
    sys.push((844, "vic_bat_state".into(), 1.0));

    let mut vebus = Vec::new();
    for ph in 1..=3u16 {
        vebus.push((2 + ph, format!("vic_in_v{ph}"), 0.1));
    }
    for ph in 1..=3u16 {
        vebus.push((11 + ph, format!("vic_in_p{ph}"), 10.0));
    }
    for ph in 1..=3u16 {
        vebus.push((14 + ph, format!("vic_out_v{ph}"), 0.1));
    }
    vebus.push((21, "vic_out_hz".into(), 0.01));
    for ph in 1..=3u16 {
        vebus.push((22 + ph, format!("vic_out_p{ph}"), 10.0));
    }
    vebus.push((29, "vic_active_in".into(), 1.0));
    vebus.push((31, "vic_vebus_state".into(), 1.0));
    vebus.push((32, "vic_vebus_err".into(), 1.0));
    vebus.push((33, "vic_switch".into(), 1.0));
    vebus.push((64, "vic_grid_lost".into(), 1.0));

    let bms = vec![
        (259, "vic_bms_v".into(), 0.01),
        (261, "vic_bms_i".into(), 0.1),
        (262, "vic_bms_temp".into(), 0.1),
        (266, "vic_bms_soc".into(), 0.1),
        (304, "vic_bms_soh".into(), 0.1),
    ];
    vec![GxDevice { unit_id: 100, regs: sys }, GxDevice { unit_id: 227, regs: vebus }, GxDevice { unit_id: 225, regs: bms }]
}

/// verticals.gx_words: register -> word for the Victron service on `unit_id`, or None.
pub fn gx_words(gx: &[GxDevice], unit_id: u8, v: &Vals) -> Option<Vec<(u16, u16)>> {
    let d = gx.iter().find(|d| d.unit_id == unit_id)?;
    Some(d.regs.iter().map(|(addr, key, scale)| (*addr, (round_int(v.g(key) / scale) & 0xFFFF) as u16)).collect())
}

fn wib_hours() -> f64 {
    let s = wib_secs_of_day();
    (s / 3600) as f64 + ((s % 3600) / 60) as f64 / 60.0 + (s % 60) as f64 / 3600.0
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Off,
    Start,
    Sync,
    Load,
    Run,
    Unload,
    Cool,
}

struct Gen {
    phase: Phase,
    tmr: f64,
}

pub struct Verticals {
    pub v: Vals,
    pub t: f64,
    inv_down: [f64; 8],
    inv_ramp: [f64; 8],
    g3: Gen,
    sync_angle: f64,
    dmd: Vec<f64>,
}

impl Verticals {
    pub fn new(devs: &[Device], gx: &[GxDevice]) -> Self {
        let keys: Vec<&str> = devs
            .iter()
            .flat_map(|d| d.tags.iter().map(|s| s.as_str()))
            .chain(gx.iter().flat_map(|d| d.regs.iter().map(|r| r.1.as_str())))
            .collect();
        let mut v = Vals::with_keys(keys);
        for (k, x) in [
            ("pv_export_mwh", 1842.6), ("gs_g1_hours", 1268.4), ("gs_g2_hours", 12483.7), ("gs_g3_hours", 11906.2),
            ("gs_g1_fuel", 64.0), ("gs_g2_fuel", 78.0), ("gs_g3_fuel", 71.0), ("gs_g1_ct", 42.0), ("gs_g2_ct", 84.0),
            ("gs_g3_ct", 40.0), ("em_in_kwh", 4_812_330.0), ("em_pdu1_kwh", 38_214.6), ("em_pdu2_kwh", 51_087.3),
            ("vsd_lvl", 68.0), ("vsd_pd", 4.5), ("vsd_sp", 4.5), ("pv_tmod", 58.0), ("pv_tamb", 31.5), ("gs_g2_rpm", 1500.0),
            ("em_pdu1_temp", 23.2), ("em_pdu2_temp", 23.6), ("em_pdu1_rh", 52.0), ("em_pdu2_rh", 53.0),
        ] {
            v.s(k, x);
        }
        for i in 1..=INVERTERS.len() {
            v.s(&format!("pv_inv{i}_temp"), 55.0);
        }
        for i in 1..=PUMPS.len() {
            v.s(&format!("vsd_p{i}_temp"), 40.0);
            v.s(&format!("vsd_p{i}_dc"), 562.0);
        }
        for (k, x) in FEEDERS.iter().zip([1_402_118.0, 1_377_904.0, 1_120_655.0, 512_380.0, 241_906.0]) {
            v.s(&format!("em_{k}_kwh"), x);
        }
        Verticals {
            v,
            t: 0.0,
            inv_down: [0.0; 8],
            inv_ramp: [1.0; 8],
            g3: Gen { phase: Phase::Off, tmr: 0.0 },
            sync_angle: 140.0,
            dmd: Vec::new(),
        }
    }

    pub fn step(&mut self, dt: f64) {
        self.t += dt;
        self.solar(dt);
        self.genset(dt);
        self.meters(dt);
        self.booster(dt);
        self.ess(dt);
    }

    fn ess(&mut self, dt: f64) {
        let t = self.t;
        let v = &mut self.v;
        let c = pmod(t, 900.0);
        let mut soc = v.g("vic_bms_soc");
        if soc == 0.0 {
            soc = 58.0;
        }
        let (mut p_bat, state);
        if c < 420.0 {
            p_bat = pmin(24000.0, 27.0 * v.g("pv_irr"))
                * (if soc < 92.0 { 1.0 } else { pmax(0.12, (100.0 - soc) / 8.0 * 0.6) });
            state = if soc < 92.0 { 3.0 } else { 4.0 };
        } else if c < 600.0 {
            p_bat = if soc > 25.0 { -16000.0 } else { 0.0 };
            state = 9.0;
        } else {
            p_bat = if soc < 99.0 { 350.0 } else { 0.0 };
            state = 5.0;
        }
        p_bat += n(60.0);
        let soc = pmax(5.0, pmin(100.0, soc + p_bat * dt / 3600.0 / (ESS_KWH * 1000.0) * 100.0 * 6.0));
        let r = 0.004;
        let ocv = 50.4 + 3.4 * soc / 100.0;
        let i_bat = p_bat / ocv;
        let vbat = ocv + i_bat * r;
        v.s("vic_bms_soc", soc);
        v.s("vic_soc", round_int(soc) as f64);
        v.s("vic_bat_w", p_bat);
        v.s("vic_bat_i", i_bat);
        v.s("vic_bms_i", i_bat);
        v.s("vic_bat_v", vbat);
        v.s("vic_bms_v", vbat);
        v.s("vic_bat_state", if p_bat > 200.0 { 1.0 } else if p_bat < -200.0 { 2.0 } else { 0.0 });
        v.s("vic_bms_temp", 27.5 + 2.5 * i_bat.abs() / 500.0 + 0.5 * (t / 600.0).sin() + n(0.03));
        v.s("vic_bms_soh", 97.4);
        let loads: Vec<f64> = [0.0, 2.1, 4.2].iter().map(|ph| 3800.0 + 600.0 * (t / 130.0 + ph).sin() + n(25.0)).collect();
        for ph in 1..=3usize {
            let vin = v.g("pv_grid_v") / 3f64.sqrt() + [0.3, -0.4, 0.2][ph - 1] + n(0.2);
            let load = loads[ph - 1];
            v.s(&format!("vic_in_v{ph}"), vin);
            v.s(&format!("vic_out_v{ph}"), vin - 0.6);
            v.s(&format!("vic_out_p{ph}"), load);
            let pin = if p_bat > 0.0 { load + p_bat / 3.0 / 0.95 } else { load + p_bat / 3.0 * 0.95 };
            v.s(&format!("vic_in_p{ph}"), pin);
            v.s(&format!("vic_cons_l{ph}"), load);
            v.s(&format!("vic_grid_l{ph}"), pin);
        }
        let hz = v.g("pv_grid_hz");
        v.s("vic_out_hz", hz);
        v.s("vic_source", 1.0);
        v.s("vic_active_in", 0.0);
        v.s("vic_vebus_state", state);
        v.s("vic_vebus_err", 0.0);
        v.s("vic_switch", 3.0);
        v.s("vic_grid_lost", 0.0);
    }

    fn solar(&mut self, dt: f64) {
        let t = self.t;
        let v = &mut self.v;
        let cloud = 0.5 * (1.0 + (t / 140.0 + 2.2 * (t / 61.0).sin()).sin());
        let dim = clamp((cloud - 0.72) / 0.28, 0.0, 1.0) * 0.5;
        v.s("pv_irr", pmax(0.0, (880.0 + 90.0 * (t / 700.0).sin()) * (1.0 - dim) + n(4.0)));
        v.s("pv_tamb", 31.5 + 1.5 * (t / 900.0).sin() + n(0.05));
        let d = (v.g("pv_tamb") + 0.03 * v.g("pv_irr") - v.g("pv_tmod")) * 0.02 * dt;
        v.add("pv_tmod", d);
        let grid_v = 402.0 + 5.0 * (t / 300.0).sin() + n(0.4);
        let grid_hz = 50.0 + 0.04 * (t / 37.0).sin() + n(0.008);
        let m = pmod(t, 600.0);
        let trip7 = 200.0 < m && m < 215.0;
        let day = clamp((wib_hours() - 6.0) / 12.0, 0.0, 1.0);
        let day_frac = (1.0 - (PI * day).cos()) / 2.0;
        let derate = 1.0 - 0.0037 * (v.g("pv_tmod") - 25.0);
        let (mut site_kw, mut site_kwh) = (0.0, 0.0);
        for (i, (_, rated, vmp, perf)) in INVERTERS.iter().copied().enumerate() {
            let p = format!("pv_inv{}_", i + 1);
            let k = |s: &str| format!("{p}{s}");
            if i == 6 && trip7 && self.inv_down[i] <= 0.0 {
                self.inv_down[i] = 120.0;
            }
            if self.inv_down[i] > 0.0 {
                self.inv_down[i] -= dt;
                v.s(&k("fault"), if self.inv_down[i] > 30.0 { 1.0 } else { 0.0 });
                v.s(&k("run"), 0.0);
                self.inv_ramp[i] = 0.0;
            } else {
                v.s(&k("fault"), 0.0);
                v.s(&k("run"), 1.0);
                self.inv_ramp[i] = pmin(1.0, self.inv_ramp[i] + dt / 25.0);
            }
            let run = v.g(&k("run"));
            let pdc = rated * DC_RATIO * v.g("pv_irr") / 1000.0 * derate * perf;
            let pac = pmin(rated * 0.995, pdc * 0.982) * self.inv_ramp[i] * run;
            v.s(&k("kw"), pmax(0.0, pac + n(0.15) * run));
            let vdc = vmp * (1.0 - 0.0035 * (v.g("pv_tmod") - 25.0));
            v.s(&k("vdc"), (if run == 0.0 { vdc * 1.21 } else { vdc }) + n(1.2));
            let kw = v.g(&k("kw"));
            v.s(&k("idc"), if run != 0.0 { kw / 0.982 * 1000.0 / v.g(&k("vdc")) } else { 0.0 });
            v.s(&k("vac"), grid_v + (1.5 + 0.5 * i as f64) * (kw / rated) + n(0.3));
            let hot = if i == 4 { 10.0 } else { 0.0 };
            let d = (v.g("pv_tamb") + 8.0 + hot + 22.0 * kw / rated - v.g(&k("temp"))) * 0.01 * dt;
            v.add(&k("temp"), d);
            v.s(&k("kwh"), rated * 4.7 * perf * day_frac * (if i == 6 { 0.93 } else { 1.0 }));
            site_kw += kw;
            site_kwh += v.g(&k("kwh"));
        }
        v.s("pv_grid_v", grid_v);
        v.s("pv_grid_hz", grid_hz);
        v.s("pv_site_kw", site_kw * 0.985);
        v.s("pv_site_kwh", site_kwh * 0.985);
        let reference = pv_kwp() * v.g("pv_irr") / 1000.0;
        v.s("pv_pr", if reference > 5.0 { clamp(v.g("pv_site_kw") / reference * 100.0, 0.0, 100.0) } else { 0.0 });
        let d = v.g("pv_site_kw") * dt / 3600.0 / 1000.0;
        v.add("pv_export_mwh", d);
    }

    fn genset(&mut self, dt: f64) {
        let t = self.t;
        let v = &mut self.v;
        let c = pmod(t, 720.0);
        let mains = !(480.0 <= c && c < 630.0);
        v.s("gs_m_ok", b(mains));
        v.s("gs_m_v", if mains { 400.0 + 4.0 * (t / 90.0).sin() + n(0.6) } else { 0.0 });
        v.s("gs_m_hz", if mains { 50.0 + 0.03 * (t / 41.0).sin() + n(0.01) } else { 0.0 });
        v.s("gs_g1_auto", 1.0);
        let since_fail = c - 480.0;
        let g1_run = 485.0 <= c && c < 720.0;
        let cranking = 485.0 <= c && c < 489.0;
        let on_load = 500.0 <= c && c < 660.0;
        v.s("gs_qg1", b(on_load));
        v.s("gs_qm", b(mains && !on_load));
        let load_a = 245.0 + 35.0 * (t / 170.0).sin() + n(2.0);
        v.s("gs_load_a_kw", if v.g("gs_qm") != 0.0 || v.g("gs_qg1") != 0.0 { load_a } else { 0.0 });
        v.s("gs_g1_run", b(g1_run && !cranking));
        let rpm_target = if g1_run && !cranking { 1500.0 } else if cranking { 220.0 } else { 0.0 };
        let rpm = pmax(0.0, ramp(v.g("gs_g1_rpm"), rpm_target, 600.0, dt) + (if g1_run { n(3.0) } else { 0.0 }));
        v.s("gs_g1_rpm", rpm);
        let up = rpm > 1400.0;
        let early = on_load && since_fail < 22.0;
        v.s("gs_g1_hz", rpm / 30.0 + (if up { n(0.02) } else { 0.0 }) - (if early { 0.4 } else { 0.0 }));
        v.s("gs_g1_v", if up { 400.0 + n(0.8) - (if early { 14.0 } else { 0.0 }) } else { rpm / 1500.0 * 380.0 });
        v.s("gs_g1_kw", if on_load { load_a } else { 0.0 });
        let oil = if g1_run { (420.0 - 0.12 * v.g("gs_g1_ct") + n(3.0)) * pmin(1.0, rpm / 1500.0) } else { 0.0 };
        v.s("gs_g1_oil", oil);
        let ct_target = if g1_run { 78.0 + 0.04 * v.g("gs_g1_kw") } else { 42.0 };
        v.s("gs_g1_ct", ramp(v.g("gs_g1_ct"), ct_target, if g1_run { 0.6 } else { 0.08 }, dt));
        v.s("gs_g1_batt", if cranking { 22.4 + n(0.1) } else { (if g1_run { 27.6 } else { 26.9 }) + n(0.03) });
        if g1_run {
            let d = (0.012 + 0.00008 * v.g("gs_g1_kw")) * dt;
            v.add("gs_g1_fuel", -d);
            v.add("gs_g1_hours", dt / 3600.0);
        }
        if v.g("gs_g1_fuel") < 18.0 {
            v.s("gs_g1_fuel", 92.0);
        }

        let load_b = 700.0 + 230.0 * (t / 260.0).sin() + 60.0 * (t / 47.0).sin() + n(6.0);
        v.s("gs_load_b_kw", load_b);
        let g3 = &mut self.g3;
        g3.tmr += dt;
        let ph = g3.phase;
        let set = |g3: &mut Gen, p: Phase| {
            g3.phase = p;
            g3.tmr = 0.0;
        };
        if ph == Phase::Off && load_b > 640.0 {
            set(g3, Phase::Start);
        } else if ph == Phase::Start && g3.tmr > 12.0 {
            set(g3, Phase::Sync);
            self.sync_angle = uniform(-170.0, 170.0);
        } else if ph == Phase::Sync {
            let slip = pmax(0.04, 0.22 - 0.012 * g3.tmr);
            self.sync_angle = pmod(self.sync_angle + 360.0 * slip * dt + 180.0, 360.0) - 180.0;
            if g3.tmr > 8.0 && self.sync_angle.abs() < 8.0 {
                set(g3, Phase::Load);
            }
        } else if ph == Phase::Load && g3.tmr > 15.0 {
            set(g3, Phase::Run);
        } else if ph == Phase::Run && load_b < 520.0 && g3.tmr > 60.0 {
            set(g3, Phase::Unload);
        } else if ph == Phase::Unload && g3.tmr > 12.0 {
            set(g3, Phase::Cool);
        } else if ph == Phase::Cool && g3.tmr > 45.0 {
            set(g3, Phase::Off);
        }
        let ph = g3.phase;
        let tmr = g3.tmr;
        let g3_brk = matches!(ph, Phase::Load | Phase::Run | Phase::Unload);
        let share3 = match ph {
            Phase::Load => 0.5 * tmr / 15.0,
            Phase::Run => 0.5,
            Phase::Unload => 0.5 * (1.0 - tmr / 12.0),
            _ => 0.0,
        };
        let bus_hz = 50.0 + 0.05 * (t / 33.0).sin() + n(0.01);
        v.s("gs_bus_hz", bus_hz);
        v.s("gs_bus_v", 400.0 + 2.0 * (t / 71.0).sin() + n(0.5));
        let sync = ph == Phase::Sync;
        for (k, brk, share) in [(2, true, 1.0 - share3), (3, g3_brk, share3)] {
            let key = |s: &str| format!("gs_g{k}_{s}");
            let running = k == 2 || ph != Phase::Off;
            v.s(&key("run"), b(running));
            v.s(&key("brk"), b(brk));
            let target_rpm = if running { 1500.0 } else { 0.0 };
            let rpm = pmax(0.0, ramp(v.g(&key("rpm")), target_rpm, 300.0, dt) + (if running { n(2.0) } else { 0.0 }));
            v.s(&key("rpm"), rpm);
            let kw = if brk { pmax(0.0, load_b * share + n(3.0)) } else { 0.0 };
            v.s(&key("kw"), kw);
            v.s(&key("share"), kw / 800.0 * 100.0);
            if brk {
                v.s(&key("hz"), bus_hz);
                let bv = v.g("gs_bus_v") + n(0.4);
                v.s(&key("v"), bv);
            } else {
                v.s(&key("hz"), rpm / 30.0 + (if !sync { 0.0 } else { pmax(0.04, 0.22 - 0.012 * tmr) }));
                v.s(
                    &key("v"),
                    pmin(1.0, rpm / 1500.0) * (if sync { 403.0 } else { 400.0 }) + (if running { n(0.5) } else { 0.0 }),
                );
            }
            let oil = if running { (450.0 - 0.15 * v.g(&key("ct")) + n(3.0)) * pmin(1.0, rpm / 1500.0) } else { 0.0 };
            v.s(&key("oil"), oil);
            let ct_target = if running { 78.0 + (if k == 2 { 0.02 } else { 0.042 }) * kw } else { 40.0 };
            v.s(&key("ct"), ramp(v.g(&key("ct")), ct_target, if running { 0.4 } else { 0.06 }, dt));
            v.s(&key("batt"), (if running { 27.5 } else { 26.8 }) + n(0.03));
            if running {
                v.add(&key("fuel"), -((0.004 + 0.00002 * kw) * dt));
                v.add(&key("hours"), dt / 3600.0);
            }
            if v.g(&key("fuel")) < 22.0 {
                v.s(&key("fuel"), 95.0);
            }
        }
        v.s("gs_sync_slip", if sync { pmax(0.04, 0.22 - 0.012 * tmr) + n(0.004) } else { 0.0 });
        v.s("gs_sync_phase", if sync { self.sync_angle } else { 0.0 });
        v.s("gs_sync_dv", if sync { (v.g("gs_g3_v") - v.g("gs_bus_v")).abs() } else { 0.0 });
    }

    fn meters(&mut self, dt: f64) {
        let t = self.t;
        let v = &mut self.v;
        let chiller_stage = 0.55 + 0.45 * (0.5 + 0.5 * (t / 210.0).sin());
        let loads = [
            (150.0 + 6.0 * (t / 130.0).sin() + n(0.6), 0.985),
            (142.0 + 5.0 * (t / 150.0 + 1.0).sin() + n(0.6), 0.983),
            (55.0 + 85.0 * chiller_stage + n(1.5), 0.86 + 0.04 * chiller_stage),
            (40.0 + 5.0 * (t / 95.0).sin() + n(0.6), 0.89),
            (21.0 + 2.0 * (t / 400.0).sin() + n(0.3), 0.92),
        ];
        let thdi = [4.2, 4.6, 24.0 + 10.0 * chiller_stage, 11.0, 17.0];
        let v_ln: Vec<f64> =
            [0.0, 2.1, 4.2].iter().map(|ph| 230.5 + 1.2 * (t / 200.0 + ph).sin() + n(0.15)).collect();
        let (mut kw_sum, mut kvar_sum) = (0.0, 0.0);
        for (j, k) in FEEDERS.iter().enumerate() {
            let (kw, pf) = loads[j];
            let pf = clamp(pf + n(0.002), 0.5, 1.0);
            v.s(&format!("em_{k}_kw"), kw);
            v.s(&format!("em_{k}_pf"), pf);
            v.s(&format!("em_{k}_i"), kw * 1000.0 / (3f64.sqrt() * 400.0 * pf));
            v.s(&format!("em_{k}_thdi"), thdi[j] + n(0.2));
            v.add(&format!("em_{k}_kwh"), kw * dt / 3600.0 * 20.0);
            kw_sum += kw;
            kvar_sum += kw * pf.acos().tan();
        }
        let kw_in = kw_sum * 1.015;
        let kvar_in = kvar_sum * 1.02;
        let pf_in = kw_in / kw_in.hypot(kvar_in);
        let i_avg = kw_in * 1000.0 / (3f64.sqrt() * 400.0 * pf_in);
        for ph in 1..=3usize {
            v.s(&format!("em_in_v{ph}"), v_ln[ph - 1]);
            v.s(&format!("em_in_i{ph}"), i_avg * (1.0 + [0.03, -0.02, -0.01][ph - 1]) + n(1.5));
        }
        v.s("em_in_kw", kw_in);
        v.s("em_in_kvar", kvar_in);
        v.s("em_in_pf", pf_in);
        v.s("em_in_hz", 50.0 + 0.03 * (t / 45.0).sin() + n(0.01));
        v.s("em_in_thdv", 2.4 + 1.6 * chiller_stage + n(0.05));
        let thd_sum = (0..5).fold(0.0, |s, j| s + thdi[j] * loads[j].0);
        v.s("em_in_thdi", thd_sum / kw_sum + n(0.2));
        v.add("em_in_kwh", kw_in * dt / 3600.0 * 20.0);
        self.dmd.push(kw_in);
        let keep = (90.0 / dt) as usize;
        if self.dmd.len() > keep {
            self.dmd.drain(..self.dmd.len() - keep);
        }
        v.s("em_in_dmd", self.dmd.iter().fold(0.0, |s, x| s + x) / self.dmd.len() as f64);
        let job = clamp((t / 75.0).sin() * 1.6 - 0.4, 0.0, 1.0);
        for (r, base) in [(1usize, 14.2), (2, 17.5)] {
            let p = |s: &str| format!("em_pdu{r}_{s}");
            let vin = v_ln[r - 1] + n(0.1);
            let amps = base + (if r == 2 { 9.5 * job } else { 0.8 * (t / 60.0).sin() }) + n(0.1);
            v.s(&p("v"), vin);
            v.s(&p("i"), amps);
            let kw = vin * amps * 0.97 / 1000.0;
            v.s(&p("kw"), kw);
            v.add(&p("kwh"), kw * dt / 3600.0 * 20.0);
            let target = 23.2 + (if r == 2 { 2.6 * job } else { 0.0 }) + 0.3 * (t / 300.0).sin();
            let d = (target - v.g(&p("temp"))) * 0.02 * dt;
            v.add(&p("temp"), d);
            v.s(&p("rh"), 52.0 + 3.0 * (t / 500.0 + r as f64).sin() + n(0.2));
        }
        let it = (loads[0].0 + loads[1].0) * 0.955;
        v.s("em_it_kw", it);
        v.s("em_pue", kw_in / it);
    }

    fn booster(&mut self, dt: f64) {
        let t = self.t;
        let v = &mut self.v;
        let demand = 300.0 + 120.0 * (t / 240.0).sin() + 30.0 * (t / 37.0).sin() + n(3.0);
        let c = pmod(t, 540.0);
        let p2_trip = 300.0 <= c && c < 420.0;
        let want = if demand < 190.0 { 1 } else if demand < 360.0 { 2 } else { 3 };
        let avail: Vec<usize> = (0..4).filter(|&i| !(i == 1 && p2_trip)).collect();
        let duty: Vec<usize> = avail.into_iter().take(want).collect();
        let lag = duty.iter().filter(|&&i| v.g(&format!("vsd_p{}_hz", i + 1)) < 28.0).count() as f64;
        let target_pd = v.g("vsd_sp") - 0.45 * lag + 0.04 * (t / 23.0).sin();
        let d = (target_pd - v.g("vsd_pd")) * 0.25 * dt + n(0.006);
        v.add("vsd_pd", d);
        let flow = pmax(0.0, demand * pmin(1.0, v.g("vsd_pd") / v.g("vsd_sp")));
        v.s("vsd_flow", flow);
        let q_each = flow / pmax(1.0, duty.len() as f64);
        let mut total_kw = 0.0;
        for (i, (model, rated)) in PUMPS.iter().copied().enumerate() {
            let p = |s: &str| format!("vsd_p{}_{s}", i + 1);
            let tripped = i == 1 && p2_trip;
            v.s(&p("fault"), b(tripped));
            v.s(&p("code"), if tripped { if model.contains("Danfoss") { 13.0 } else { 2310.0 } } else { 0.0 });
            let hz_target = if duty.contains(&i) { clamp(33.0 + 15.0 * q_each / 190.0, 30.0, 50.0) } else { 0.0 };
            if tripped {
                v.s(&p("hz"), 0.0);
            } else {
                let hz = pmax(0.0, ramp(v.g(&p("hz")), hz_target, 2.5, dt) + (if hz_target != 0.0 { n(0.05) } else { 0.0 }));
                v.s(&p("hz"), hz);
            }
            let hz = v.g(&p("hz"));
            v.s(&p("run"), b(hz > 0.5));
            v.s(&p("rpm"), hz * 29.6);
            let kw = if hz > 0.5 { rated * 0.82 * (hz / 50.0).powf(3.0) + 1.2 } else { 0.0 };
            v.s(&p("kw"), kw + (if kw != 0.0 { n(0.1) } else { 0.0 }));
            v.s(&p("amp"), if kw != 0.0 { kw * 1000.0 / (3f64.sqrt() * 400.0 * 0.86 * 0.94) + 9.0 } else { 0.0 });
            let d = (36.0 + 0.9 * kw - v.g(&p("temp"))) * 0.01 * dt;
            v.add(&p("temp"), d);
            v.s(&p("dc"), 561.0 - 0.15 * kw + n(0.8));
            total_kw += v.g(&p("kw"));
        }
        v.s("vsd_kw", total_kw);
        v.s("vsd_sec", if flow > 20.0 { total_kw / flow } else { 0.0 });
        v.s("vsd_ps", 0.35 + 0.006 * v.g("vsd_lvl") - 0.0003 * flow + n(0.004));
        let inflow = 300.0 + 40.0 * (t / 600.0).sin();
        let lvl = clamp(v.g("vsd_lvl") + (inflow - flow) / 2500.0 * dt * 0.3, 5.0, 99.0);
        v.s("vsd_lvl", lvl);
        v.s("vsd_sp", 4.5);
    }
}
