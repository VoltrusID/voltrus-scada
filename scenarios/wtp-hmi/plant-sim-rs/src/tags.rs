//! The tag tables of the vertical sites and the packaging line: every value's display name, unit, range, alarm limits
//! and decimals, and the devices they belong to, in register order. This file is the single place to change them:
//! the model reads its keys from here, and seed.py builds the demo project from `voltrus-plant-sim tags`, which prints
//! these tables (and the line's PLC address maps) as JSON. The WTP's own tags are in plant.rs (`TAGS`) and seed.py.

use crate::line::{self, CipType, MACHINES, S7Layout, S7Type};
use crate::verticals::{DC_RATIO, FEEDERS, INVERTERS, PUMPS};

/// One value: key, display name, unit, min, max, high warn, high crit (0 = no high alarm), decimals, low warn/crit.
#[derive(Clone, Debug)]
pub struct Tag {
    pub key: String,
    pub name: String,
    pub unit: &'static str,
    pub lo: f64,
    pub hi: f64,
    pub warn: f64,
    pub crit: f64,
    pub dec: u8,
    pub low: Option<(f64, f64)>,
}

impl Tag {
    fn low(&mut self, warn: f64, crit: f64) {
        self.low = Some((warn, crit));
    }
}

#[derive(Default)]
struct Tags(Vec<Tag>);

impl Tags {
    #[allow(clippy::too_many_arguments)]
    fn tag(&mut self, key: impl Into<String>, name: impl Into<String>, unit: &'static str, lo: f64, hi: f64, warn: f64,
        crit: f64, dec: u8) -> &mut Tag {
        self.0.push(Tag { key: key.into(), name: name.into(), unit, lo, hi, warn, crit, dec, low: None });
        self.0.last_mut().unwrap()
    }
    /// A digital status value.
    fn dig(&mut self, key: impl Into<String>, name: impl Into<String>) {
        self.tag(key, name, "", 0., 1., 0., 0., 0);
    }
    /// A digital fault: critical alarm at 1.
    fn fault(&mut self, key: impl Into<String>, name: impl Into<String>) {
        self.tag(key, name, "", 0., 1., 0., 1., 0);
    }
}

/// A vertical site: one Modbus device, float32 big-endian from `base`, two words per tag in this order.
pub struct Site {
    pub id: &'static str,
    pub name: &'static str,
    pub base: u16,
    pub unit_id: u8,
    pub tags: Vec<Tag>,
}

/// A Victron GX service on its own unit ID: (register, tag, register type, scale), engineering value = raw x scale.
pub struct GxService {
    pub id: &'static str,
    pub name: &'static str,
    pub unit_id: u8,
    pub regs: Vec<(u16, Tag, &'static str, f64)>,
}

pub fn sites() -> Vec<Site> {
    let mut out = Vec::new();

    // ── Solar O&M ──
    let mut t = Tags::default();
    t.tag("pv_irr", "Irradiance POA RT-01", "W/m²", 0., 1200., 0., 0., 0);
    t.tag("pv_tmod", "Module Temperature TT-02", "°C", 0., 90., 75., 85., 1);
    t.tag("pv_tamb", "Ambient Temperature TT-03", "°C", 0., 50., 0., 0., 1);
    t.tag("pv_site_kw", "Site AC Power Export Meter", "kW", 0., 900., 0., 0., 0);
    t.tag("pv_site_kwh", "Site Energy Today", "kWh", 0., 5000., 0., 0., 0);
    t.tag("pv_pr", "Performance Ratio", "%", 0., 100., 0., 0., 1).low(68., 58.);
    t.tag("pv_grid_v", "Grid Voltage 400 V", "V", 360., 440., 424., 432., 1).low(380., 370.);
    t.tag("pv_grid_hz", "Grid Frequency", "Hz", 49., 51., 50.4, 50.6, 2).low(49.6, 49.4);
    t.tag("pv_export_mwh", "Export Energy Total", "MWh", 0., 10_000., 0., 0., 1);
    for (i, (model, rated, _, _)) in INVERTERS.iter().enumerate() {
        let (i, p) = (i + 1, format!("pv_inv{}_", i + 1));
        t.tag(format!("{p}kw"), format!("INV-0{i} AC Power"), "kW", 0., *rated, 0., 0., 1);
        t.tag(format!("{p}kwh"), format!("INV-0{i} Energy Today"), "kWh", 0., rated * 6., 0., 0., 0);
        t.tag(format!("{p}vdc"), format!("INV-0{i} DC Voltage"), "V", 0., 1100., 0., 0., 0);
        t.tag(format!("{p}idc"), format!("INV-0{i} DC Current"), "A", 0., 250., 0., 0., 1);
        t.tag(format!("{p}vac"), format!("INV-0{i} AC Voltage L-L"), "V", 0., 480., 0., 0., 0);
        t.tag(format!("{p}temp"), format!("INV-0{i} Internal Temperature"), "°C", 0., 90., 68., 78., 1);
        t.dig(format!("{p}run"), format!("INV-0{i} {model} Grid-Connected"));
        t.fault(format!("{p}fault"), format!("INV-0{i} {model} Fault"));
    }
    out.push(Site { id: "plts_cikarang", name: "PLTS Atap 1 MWp (8 inverters)", base: 1000, unit_id: 11, tags: t.0 });

    // ── Genset house ──
    let mut t = Tags::default();
    t.tag("gs_m_v", "PLN Mains Voltage L-L", "V", 0., 480., 440., 456., 0).low(370., 340.);
    t.tag("gs_m_hz", "PLN Mains Frequency", "Hz", 0., 55., 0., 0., 2);
    t.dig("gs_m_ok", "PLN Mains Available");
    t.dig("gs_qm", "ATS Mains Breaker Q-PLN");
    t.dig("gs_qg1", "ATS Generator Breaker Q-G1");
    t.tag("gs_load_a_kw", "Building A Load", "kW", 0., 500., 0., 0., 0);
    t.dig("gs_g1_auto", "GEN-01 DSE7320 in Auto");
    t.dig("gs_g1_run", "GEN-01 Engine Running");
    t.tag("gs_g1_v", "GEN-01 Voltage L-L", "V", 0., 480., 0., 0., 0);
    t.tag("gs_g1_hz", "GEN-01 Frequency", "Hz", 0., 55., 0., 0., 2);
    t.tag("gs_g1_kw", "GEN-01 Active Power", "kW", 0., 400., 360., 390., 0);
    t.tag("gs_g1_rpm", "GEN-01 Engine Speed", "RPM", 0., 1800., 0., 0., 0);
    t.tag("gs_g1_oil", "GEN-01 Oil Pressure", "kPa", 0., 700., 0., 0., 0);
    t.tag("gs_g1_ct", "GEN-01 Coolant Temperature", "°C", 0., 120., 95., 104., 0);
    t.tag("gs_g1_fuel", "GEN-01 Fuel Level", "%", 0., 100., 0., 0., 0).low(30., 15.);
    t.tag("gs_g1_batt", "GEN-01 Battery Voltage", "V", 0., 32., 0., 0., 1).low(21., 18.);
    t.tag("gs_g1_hours", "GEN-01 Engine Hours", "h", 0., 99_999., 0., 0., 1);
    t.tag("gs_bus_v", "Sync Bus Voltage L-L", "V", 0., 480., 0., 0., 0);
    t.tag("gs_bus_hz", "Sync Bus Frequency", "Hz", 0., 55., 0., 0., 2);
    t.tag("gs_load_b_kw", "Building B Load", "kW", 0., 1600., 1350., 1500., 0);
    for n in [2, 3] {
        let p = format!("gs_g{n}_");
        t.dig(format!("{p}run"), format!("GEN-0{n} Engine Running"));
        t.dig(format!("{p}brk"), format!("GEN-0{n} Breaker Q-G{n}"));
        t.tag(format!("{p}v"), format!("GEN-0{n} Voltage L-L"), "V", 0., 480., 0., 0., 0);
        t.tag(format!("{p}hz"), format!("GEN-0{n} Frequency"), "Hz", 0., 55., 0., 0., 2);
        t.tag(format!("{p}kw"), format!("GEN-0{n} Active Power"), "kW", 0., 800., 720., 780., 0);
        t.tag(format!("{p}share"), format!("GEN-0{n} Load Share"), "%", 0., 100., 0., 0., 0);
        t.tag(format!("{p}rpm"), format!("GEN-0{n} Engine Speed"), "RPM", 0., 1800., 0., 0., 0);
        t.tag(format!("{p}oil"), format!("GEN-0{n} Oil Pressure"), "kPa", 0., 700., 0., 0., 0);
        t.tag(format!("{p}ct"), format!("GEN-0{n} Coolant Temperature"), "°C", 0., 120., 95., 104., 0);
        t.tag(format!("{p}fuel"), format!("GEN-0{n} Fuel Level"), "%", 0., 100., 0., 0., 0).low(30., 15.);
        t.tag(format!("{p}batt"), format!("GEN-0{n} Battery Voltage"), "V", 0., 32., 0., 0., 1).low(21., 18.);
        t.tag(format!("{p}hours"), format!("GEN-0{n} Engine Hours"), "h", 0., 99_999., 0., 0., 1);
    }
    t.tag("gs_sync_slip", "Synchroscope Slip Frequency", "Hz", -0.5, 0.5, 0., 0., 2);
    t.tag("gs_sync_phase", "Synchroscope Phase Angle", "°", -180., 180., 0., 0., 0);
    t.tag("gs_sync_dv", "Synchroscope Voltage Difference", "V", 0., 40., 0., 0., 1);
    out.push(Site { id: "genset_house", name: "Genset House (DSE7320 MKII + 2 × HGM9520N)", base: 2000, unit_id: 21, tags: t.0 });

    // ── Energy monitoring / data centre ──
    let mut t = Tags::default();
    for ph in 1..=3 {
        t.tag(format!("em_in_v{ph}"), format!("Incomer Voltage L{ph}-N"), "V", 200., 260., 245., 253., 1).low(213., 207.);
    }
    for ph in 1..=3 {
        t.tag(format!("em_in_i{ph}"), format!("Incomer Current L{ph}"), "A", 0., 1600., 0., 0., 0);
    }
    t.tag("em_in_kw", "Incomer Active Power", "kW", 0., 1000., 0., 0., 1);
    t.tag("em_in_kvar", "Incomer Reactive Power", "kvar", 0., 600., 0., 0., 1);
    t.tag("em_in_pf", "Incomer Power Factor", "", 0.7, 1., 0., 0., 3).low(0.88, 0.85);
    t.tag("em_in_hz", "Incomer Frequency", "Hz", 49., 51., 0., 0., 2);
    t.tag("em_in_thdv", "Incomer THD Voltage", "%", 0., 10., 5., 8., 1);
    t.tag("em_in_thdi", "Incomer THD Current", "%", 0., 40., 20., 25., 1);
    t.tag("em_in_kwh", "Incomer Energy Import", "kWh", 0., 99_999_999., 0., 0., 0);
    t.tag("em_in_dmd", "Incomer Demand 15 min", "kW", 0., 700., 560., 600., 0);
    for (k, name, _) in FEEDERS {
        t.tag(format!("em_{k}_kw"), format!("{name} Active Power"), "kW", 0., 300., 0., 0., 1);
        t.tag(format!("em_{k}_kwh"), format!("{name} Energy"), "kWh", 0., 99_999_999., 0., 0., 0);
        t.tag(format!("em_{k}_pf"), format!("{name} Power Factor"), "", 0.6, 1., 0., 0., 3);
        t.tag(format!("em_{k}_i"), format!("{name} Current Avg"), "A", 0., 500., 0., 0., 0);
        t.tag(format!("em_{k}_thdi"), format!("{name} THD Current"), "%", 0., 50., 30., 40., 1);
    }
    for r in 1..=2 {
        let (p, rack) = (format!("em_pdu{r}_"), format!("Rack A0{r} PX3"));
        t.tag(format!("{p}i"), format!("{rack} Inlet Current"), "A", 0., 32., 25.6, 28.8, 1);
        t.tag(format!("{p}kw"), format!("{rack} Active Power"), "kW", 0., 7.4, 0., 0., 2);
        t.tag(format!("{p}kwh"), format!("{rack} Energy"), "kWh", 0., 9_999_999., 0., 0., 1);
        t.tag(format!("{p}v"), format!("{rack} Inlet Voltage"), "V", 200., 260., 0., 0., 1);
        t.tag(format!("{p}temp"), format!("Rack A0{r} Inlet Air Temperature"), "°C", 15., 35., 27., 32., 1);
        t.tag(format!("{p}rh"), format!("Rack A0{r} Humidity"), "%RH", 0., 100., 70., 80., 0);
    }
    t.tag("em_it_kw", "IT Load UPS Output", "kW", 0., 400., 0., 0., 1);
    t.tag("em_pue", "PUE", "", 1., 3., 1.9, 2.2, 2);
    out.push(Site { id: "mdp_01", name: "MDP-01 Energy Meters (PM5560, 5 × PM5100, 2 × PX3)", base: 3000, unit_id: 31, tags: t.0 });

    // ── Booster pump station ──
    let mut t = Tags::default();
    t.tag("vsd_lvl", "Ground Reservoir GR-01 Level", "%", 0., 100., 95., 98., 1).low(30., 20.);
    t.tag("vsd_ps", "Suction Pressure PT-01", "bar", 0., 2., 0., 0., 2);
    t.tag("vsd_pd", "Header Pressure PT-02", "bar", 0., 8., 5.5, 6., 2).low(3.9, 3.4);
    t.tag("vsd_sp", "Header Pressure Setpoint", "bar", 0., 8., 0., 0., 2);
    t.tag("vsd_flow", "Header Flow FT-02", "m³/h", 0., 600., 0., 0., 0);
    t.tag("vsd_kw", "Station Power", "kW", 0., 200., 0., 0., 1);
    t.tag("vsd_sec", "Specific Energy", "kWh/m³", 0., 0.5, 0., 0., 3);
    for (n, (model, kw)) in PUMPS.iter().enumerate() {
        let (n, p) = (n + 1, format!("vsd_p{}_", n + 1));
        let (warn, crit) = if *kw == 37. { (78., 85.) } else { (92., 98.) };
        t.dig(format!("{p}run"), format!("P-0{n} Running"));
        t.fault(format!("{p}fault"), format!("P-0{n} {model} Trip"));
        t.tag(format!("{p}hz"), format!("P-0{n} Output Frequency"), "Hz", 0., 50., 0., 0., 1);
        t.tag(format!("{p}rpm"), format!("P-0{n} Motor Speed"), "rpm", 0., 1500., 0., 0., 0);
        t.tag(format!("{p}amp"), format!("P-0{n} Motor Current"), "A", 0., 100., warn, crit, 1);
        t.tag(format!("{p}kw"), format!("P-0{n} Motor Power"), "kW", 0., *kw, 0., 0., 1);
        t.tag(format!("{p}temp"), format!("P-0{n} Heatsink Temperature"), "°C", 0., 100., 75., 85., 0);
        t.tag(format!("{p}dc"), format!("P-0{n} DC-Link Voltage"), "V", 0., 800., 0., 0., 0);
        t.tag(format!("{p}code"), format!("P-0{n} Active Fault Code"), "", 0., 9999., 0., 0., 0);
    }
    out.push(Site { id: "booster_station", name: "Booster Pump Station (2 × FC 302, 2 × ACS580)", base: 4000, unit_id: 41, tags: t.0 });
    out
}

/// The solar site's Victron ESS, read the way a Cerbo GX serves it: three Quattro 48/15000 (one per phase) and a
/// 61 kWh lithium bank on a Lynx Smart BMS, each service on its own unit ID with int16/uint16 registers at the
/// addresses and scale factors of Victron's register list.
pub fn gx_services() -> Vec<GxService> {
    struct Gx(Vec<(u16, Tag, &'static str, f64)>);
    impl Gx {
        #[allow(clippy::too_many_arguments)]
        fn reg(&mut self, addr: u16, typ: &'static str, scale: f64, key: impl Into<String>, name: impl Into<String>,
            unit: &'static str, lo: f64, hi: f64, warn: f64, crit: f64, dec: u8) -> &mut Tag {
            let mut t = Tags::default();
            t.tag(key, name, unit, lo, hi, warn, crit, dec);
            self.0.push((addr, t.0.pop().unwrap(), typ, scale));
            &mut self.0.last_mut().unwrap().1
        }
    }

    let mut g = Gx(Vec::new());
    for ph in 1..=3u16 {
        g.reg(816 + ph, "uint16", 1., format!("vic_cons_l{ph}"), format!("ESS Critical Load L{ph}"), "W", 0., 15000., 0., 0., 0);
    }
    for ph in 1..=3u16 {
        g.reg(819 + ph, "int16", 1., format!("vic_grid_l{ph}"), format!("ESS Grid L{ph}"), "W", -15000., 15000., 0., 0., 0);
    }
    g.reg(826, "int16", 1., "vic_source", "ESS Active Input Source", "", 0., 240., 0., 0., 0);
    g.reg(840, "uint16", 0.1, "vic_bat_v", "ESS Battery Voltage", "V", 44., 58., 0., 0., 1);
    g.reg(841, "int16", 0.1, "vic_bat_i", "ESS Battery Current", "A", -600., 600., 0., 0., 1);
    g.reg(842, "int16", 1., "vic_bat_w", "ESS Battery Power", "W", -30000., 30000., 0., 0., 0);
    g.reg(843, "uint16", 1., "vic_soc", "ESS Battery State of Charge", "%", 0., 100., 0., 0., 0).low(20., 10.);
    g.reg(844, "uint16", 1., "vic_bat_state", "ESS Battery State", "", 0., 2., 0., 0., 0);
    let system = GxService { id: "victron_gx_system", name: "Victron Cerbo GX system (unit 100)", unit_id: 100, regs: g.0 };

    let mut g = Gx(Vec::new());
    for ph in 1..=3u16 {
        g.reg(2 + ph, "uint16", 0.1, format!("vic_in_v{ph}"), format!("Quattro AC-in Voltage L{ph}"), "V", 180., 260., 0., 0., 1);
    }
    for ph in 1..=3u16 {
        g.reg(11 + ph, "int16", 10., format!("vic_in_p{ph}"), format!("Quattro AC-in Power L{ph}"), "W", -15000., 15000., 0., 0., 0);
    }
    for ph in 1..=3u16 {
        g.reg(14 + ph, "uint16", 0.1, format!("vic_out_v{ph}"), format!("Quattro AC-out Voltage L{ph}"), "V", 180., 260., 0., 0., 1)
            .low(207., 196.);
    }
    g.reg(21, "int16", 0.01, "vic_out_hz", "Quattro AC-out Frequency", "Hz", 45., 55., 0., 0., 2);
    for ph in 1..=3u16 {
        g.reg(22 + ph, "int16", 10., format!("vic_out_p{ph}"), format!("Quattro AC-out Power L{ph}"), "W", 0., 15000., 0., 0., 0);
    }
    g.reg(29, "uint16", 1., "vic_active_in", "Quattro Active Input", "", 0., 240., 0., 0., 0);
    g.reg(31, "uint16", 1., "vic_vebus_state", "Quattro VE.Bus State", "", 0., 252., 0., 0., 0);
    g.reg(32, "uint16", 1., "vic_vebus_err", "Quattro VE.Bus Error", "", 0., 30., 0., 1., 0);
    g.reg(33, "uint16", 1., "vic_switch", "Quattro Switch Position", "", 0., 4., 0., 0., 0);
    g.reg(64, "uint16", 1., "vic_grid_lost", "Quattro Grid Lost Alarm", "", 0., 2., 1., 2., 0);
    let vebus = GxService { id: "victron_gx_vebus", name: "Victron 3 x Quattro 48-15000 VE.Bus (unit 227)", unit_id: 227, regs: g.0 };

    let mut g = Gx(Vec::new());
    g.reg(259, "uint16", 0.01, "vic_bms_v", "Lynx BMS Battery Voltage", "V", 44., 58., 0., 0., 2);
    g.reg(261, "int16", 0.1, "vic_bms_i", "Lynx BMS Battery Current", "A", -600., 600., 0., 0., 1);
    g.reg(262, "int16", 0.1, "vic_bms_temp", "Lynx BMS Battery Temperature", "°C", 0., 60., 40., 45., 1);
    g.reg(266, "uint16", 0.1, "vic_bms_soc", "Lynx BMS State of Charge", "%", 0., 100., 0., 0., 1);
    g.reg(304, "uint16", 0.1, "vic_bms_soh", "Lynx BMS State of Health", "%", 0., 100., 0., 0., 1);
    let bms = GxService { id: "victron_gx_bms", name: "Victron Lynx Smart BMS (unit 225)", unit_id: 225, regs: g.0 };

    vec![system, vebus, bms]
}

/// The packaging line's values, in order.
pub fn line_tags() -> Vec<Tag> {
    let mut t = Tags::default();
    for m in &MACHINES {
        let (k, label) = (m.key, m.label);
        let m4 = k == "m4";
        let count_unit = if m4 { "cases" } else { "pcs" };
        t.tag(format!("{k}_run"), format!("{label} Running"), "", 0., 1., 0., 0., 0);
        t.tag(format!("{k}_fault"), format!("{label} Fault"), "", 0., 1., 0., 1., 0);
        t.tag(format!("{k}_code"), format!("{label} Stop Code"), "", 0., 99., 0., 0., 0);
        t.tag(format!("{k}_speed"), format!("{label} Speed"), if m4 { "cpm" } else { "bpm" }, 0., 400., 0., 0., 0);
        t.tag(format!("{k}_cycle"), format!("{label} Cycle Time"), if m4 { "s" } else { "ms" }, 0., if m4 { 6. } else { 400. },
            0., 0., if m4 { 2 } else { 0 });
        t.tag(format!("{k}_good"), format!("{label} Good Count"), count_unit, 0., 200_000., 0., 0., 0);
        t.tag(format!("{k}_rej"), format!("{label} Reject Count"), count_unit, 0., 10_000., 0., 0., 0);
        t.tag(format!("{k}_oee"), format!("{label} OEE"), "%", 0., 100., 0., 0., 1).low(65., 50.);
        t.tag(format!("{k}_avail"), format!("{label} Availability"), "%", 0., 100., 0., 0., 1);
        t.tag(format!("{k}_perf"), format!("{label} Performance"), "%", 0., 100., 0., 0., 1);
        t.tag(format!("{k}_qual"), format!("{label} Quality"), "%", 0., 100., 0., 0., 1);
        t.tag(format!("{k}_down"), format!("{label} Downtime This Shift"), "min", 0., 480., 0., 0., 1);
    }
    t.tag("m1_bowl", "M1 Filler Bowl Level", "%", 0., 100., 0., 0., 1).low(40., 25.);
    t.tag("m1_temp", "M1 Filler Product Temperature", "°C", 0., 40., 28., 32., 1);
    t.tag("m2_torque", "M2 Capper Application Torque", "Ncm", 0., 300., 230., 250., 0);
    t.tag("m3_stock", "M3 Labeller Label Reel Remaining", "%", 0., 100., 0., 0., 0).low(15., 5.);
    t.tag("g120_run", "G120 Conveyor Running", "", 0., 1., 0., 0., 0);
    t.tag("g120_fault", "G120 Conveyor Fault", "", 0., 1., 0., 1., 0);
    t.tag("g120_hz", "G120 Conveyor Output Frequency", "Hz", 0., 50., 0., 0., 1);
    t.tag("g120_rpm", "G120 Conveyor Motor Speed", "rpm", 0., 1500., 0., 0., 0);
    t.tag("g120_amp", "G120 Conveyor Motor Current", "A", 0., 10., 7.5, 8.5, 2);
    t.tag("g120_torque", "G120 Conveyor Torque", "%", 0., 150., 110., 130., 0);
    t.tag("g120_kw", "G120 Conveyor Power", "kW", 0., 4., 0., 0., 2);
    t.tag("line_oee", "Line 2 OEE", "%", 0., 100., 0., 0., 1).low(65., 50.);
    t.tag("line_output", "Line 2 Output This Shift", "bottles", 0., 200_000., 0., 0., 0);
    t.tag("line_plan", "Line 2 Shift Plan", "bottles", 0., 200_000., 0., 0., 0);
    t.tag("line_rate", "Line 2 Output Rate", "bpm", 0., 400., 0., 0., 0);
    t.tag("dt_jam", "Line 2 Downtime Jams", "min", 0., 480., 0., 0., 1);
    t.tag("dt_material", "Line 2 Downtime Material Out", "min", 0., 480., 0., 0., 1);
    t.tag("dt_flow", "Line 2 Downtime Starved or Blocked", "min", 0., 480., 0., 0., 1);
    t.tag("dt_other", "Line 2 Downtime Other", "min", 0., 480., 0., 0., 1);
    t.0
}

// ── `voltrus-plant-sim tags`: the tables above and the line's PLC maps as JSON, for seed.py ──

struct Json(String);

impl Json {
    fn raw(&mut self, s: &str) -> &mut Self {
        self.0.push_str(s);
        self
    }
    fn str(&mut self, s: &str) -> &mut Self {
        self.0.push('"');
        for c in s.chars() {
            match c {
                '"' => self.0.push_str("\\\""),
                '\\' => self.0.push_str("\\\\"),
                c if (c as u32) < 0x20 => self.0.push_str(&format!("\\u{:04x}", c as u32)),
                c => self.0.push(c),
            }
        }
        self.0.push('"');
        self
    }
    /// Shortest round-trip form; integral values without a fraction (as JSON from Python ints).
    fn num(&mut self, x: f64) -> &mut Self {
        self.0.push_str(&format!("{x}"));
        self
    }
    fn key(&mut self, k: &str) -> &mut Self {
        self.str(k).raw(":")
    }
    fn list<T>(&mut self, items: impl IntoIterator<Item = T>, mut f: impl FnMut(&mut Self, T)) -> &mut Self {
        self.raw("[");
        for (i, x) in items.into_iter().enumerate() {
            if i > 0 {
                self.raw(",");
            }
            f(self, x);
        }
        self.raw("]")
    }
    /// [key, name, unit, min, max, warn, crit, decimals, low_warn, low_crit] (null when there is no low alarm)
    fn tag(&mut self, t: &Tag) -> &mut Self {
        self.raw("[").str(&t.key).raw(",").str(&t.name).raw(",").str(t.unit);
        for x in [t.lo, t.hi, t.warn, t.crit, t.dec as f64] {
            self.raw(",").num(x);
        }
        match t.low {
            Some((w, c)) => self.raw(",").num(w).raw(",").num(c),
            None => self.raw(",null,null"),
        };
        self.raw("]")
    }
    fn s7(&mut self, layout: &S7Layout) -> &mut Self {
        self.list(layout, |j, (db, items)| {
            j.raw("[").num(*db as f64).raw(",");
            j.list(items, |j, (key, ty)| {
                let (addr, ty) = match *ty {
                    S7Type::Bool { byte, bit } => (format!("DBX{byte}.{bit}"), "bool"),
                    S7Type::Int(o) => (format!("DBW{o}"), "int"),
                    S7Type::Dint(o) => (format!("DBD{o}"), "dint"),
                    S7Type::Real(o) => (format!("DBD{o}"), "real"),
                };
                j.raw("[").str(key).raw(",").str(&addr).raw(",").str(ty).raw("]");
            });
            j.raw("]");
        })
    }
}

/// The JSON seed.py reads. Shape (lists keep the declaration order, which is the register order):
///   {"verticals": {"meta": [tag...], "inverters", "dc_ratio", "feeders", "pumps",
///                  "devices": [{"id","name","base","unit_id","tags":[key...]}],
///                  "gx_devices": [{"id","name","unit_id","regs":[[register,key,type,scale]...]}]},
///    "line": {"meta": [tag...], "machines", "melsec": [[register,key,type,scale]...],
///             "s7_filler"/"s7_packer": [[db,[[key,address,type]...]]...], "enip_tags": [[cip name,key,cip type]...]}}
pub fn json() -> String {
    let (sites, gx, line_tags) = (sites(), gx_services(), line_tags());
    let mut j = Json(String::new());
    j.raw("{").key("verticals").raw("{").key("meta");
    let meta: Vec<&Tag> = sites.iter().flat_map(|s| &s.tags).chain(gx.iter().flat_map(|g| g.regs.iter().map(|r| &r.1))).collect();
    j.list(meta, |j, t| {
        j.tag(t);
    });
    j.raw(",").key("inverters").list(INVERTERS, |j, (model, rated, vmp, perf)| {
        j.raw("[").str(model).raw(",").num(rated).raw(",").num(vmp).raw(",").num(perf).raw("]");
    });
    j.raw(",").key("dc_ratio").num(DC_RATIO);
    j.raw(",").key("feeders").list(FEEDERS, |j, (k, name, label)| {
        j.raw("[").str(k).raw(",").str(name).raw(",").str(label).raw("]");
    });
    j.raw(",").key("pumps").list(PUMPS, |j, (model, kw)| {
        j.raw("[").str(model).raw(",").num(kw).raw("]");
    });
    j.raw(",").key("devices").list(&sites, |j, s| {
        j.raw("{").key("id").str(s.id).raw(",").key("name").str(s.name).raw(",").key("base").num(s.base as f64);
        j.raw(",").key("unit_id").num(s.unit_id as f64).raw(",").key("tags").list(&s.tags, |j, t| {
            j.str(&t.key);
        });
        j.raw("}");
    });
    j.raw(",").key("gx_devices").list(&gx, |j, g| {
        j.raw("{").key("id").str(g.id).raw(",").key("name").str(g.name).raw(",").key("unit_id").num(g.unit_id as f64);
        j.raw(",").key("regs").list(&g.regs, |j, (addr, t, ty, scale)| {
            j.raw("[").num(*addr as f64).raw(",").str(&t.key).raw(",").str(ty).raw(",").num(*scale).raw("]");
        });
        j.raw("}");
    });
    j.raw("},").key("line").raw("{").key("meta").list(&line_tags, |j, t| {
        j.tag(t);
    });
    j.raw(",").key("machines").list(&MACHINES, |j, m| {
        j.raw("[").str(m.key).raw(",").str(m.label).raw(",").str(m.plc).raw(",").str(m.proto);
        for x in [m.rated, m.rej, m.a0, m.p0] {
            j.raw(",").num(x);
        }
        let (period, duration, offset, code) = m.fault;
        j.raw(",[").num(period).raw(",").num(duration).raw(",").num(offset).raw(",").num(code as f64).raw("]]");
    });
    j.raw(",").key("melsec").list(line::melsec(), |j, (addr, key, int32, scale)| {
        j.raw("[").num(addr as f64).raw(",").str(key).raw(",").str(if int32 { "int32" } else { "int16" });
        j.raw(",").num(scale).raw("]");
    });
    j.raw(",").key("s7_filler").s7(&line::s7_filler());
    j.raw(",").key("s7_packer").s7(&line::s7_packer());
    j.raw(",").key("enip_tags").list(line::enip_tags(), |j, (cip, key, ty)| {
        let ty = match ty {
            CipType::Bool => "BOOL",
            CipType::Int => "INT",
            CipType::Dint => "DINT",
            CipType::Real => "REAL",
        };
        j.raw("[").str(&cip).raw(",").str(&key).raw(",").str(ty).raw("]");
    });
    j.raw("}}");
    j.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_server_naming_convention() {
        let sites = sites();
        let gx = gx_services();
        let line = line_tags();
        let all = sites.iter().flat_map(|s| &s.tags).chain(gx.iter().flat_map(|g| g.regs.iter().map(|r| &r.1))).chain(&line);
        let mut seen = std::collections::HashSet::new();
        for t in all {
            assert!(t.name.chars().all(|c| c.is_ascii_alphanumeric() || " _.-".contains(c)), "tag name {:?}", t.name);
            assert!(seen.insert(t.key.clone()), "duplicate key {}", t.key);
        }
    }

    #[test]
    fn tags_json_matches_the_fixture() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tags.json");
        let got = json() + "\n";
        if std::env::var_os("UPDATE_FIXTURES").is_some() {
            std::fs::write(path, &got).unwrap();
        }
        let want = std::fs::read_to_string(path).unwrap();
        assert!(got == want, "tags JSON differs from tests/fixtures/tags.json (rerun with UPDATE_FIXTURES=1 if intended)");
    }
}
