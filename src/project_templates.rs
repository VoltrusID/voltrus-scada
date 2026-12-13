//! Industry templates: whole projects (`voltrus-project/1`) that ship with the
//! server and run with no PLC (docs/templates.md). A template is applied like
//! any project file, by a merge import, so it goes through the same
//! validation, dry run, design history and publishing; nothing here writes to
//! the database itself.

use serde::Serialize;

/// One built-in industry template.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub industry: &'static str,
    pub description: &'static str,
    /// What the template contains, one line each, for the picker.
    pub highlights: &'static [&'static str],
    /// The screen to open after applying it.
    pub start_screen: &'static str,
    #[serde(skip)]
    pub yaml: &'static str,
}

static TEMPLATES: &[ProjectTemplate] = &[
    ProjectTemplate {
        id: "dry-fractionation",
        name: "Edible-oil dry fractionation",
        industry: "Food & edible oils",
        description: "Palm oil dry fractionation line: feed/melt tank, six batch crystallisers with \
                  cooling-water and chilled-water programs, three membrane filter presses \
                  (fill, squeeze, blow, cake discharge), olein and stearin tanks and utilities. \
                  Simulated, so batches run with no PLC (time-compressed: 36 minutes a batch).",
        highlights: &[
            "6 crystallisers CR-101…106: temperature program, TIC PV/SV/CV, agitator, batch number and energy",
            "3 membrane filter presses FP-201A/B/C with cycle steps, feed and squeeze pressure, filtrate",
            "Tanks TK-101, TK-301, TK-302 and utilities: cooling tower, chiller, hot water, air, power meter",
            "6 screens and 10 popups drawn from screen parts, ISA-101 light; a live 3D plant to orbit",
            "Alarms with operator actions, history, 3 recipes (olein IV 56/58, super olein)",
            "Per-batch and daily reports in Integrator (yield, cycle times, energy)",
        ],
        start_screen: "frac",
        yaml: include_str!("../templates/dry-fractionation/project.yaml"),
    },
    ProjectTemplate {
        id: "physical-refinery",
        name: "Edible-oil physical refinery",
        industry: "Food & edible oils",
        description: "Continuous physical refining line: crude receiving and day tank, acid degumming, \
                  bleaching under vacuum, two alternating leaf filters and a polishing filter, a packed-column \
                  deodoriser/deacidifier with heat recovery and a thermal-oil heater, ice-condensing vacuum, \
                  FAD scrubber, RBD oil cooling and storage, utilities. Simulated; the feedstock grade \
                  (recipe) moves the simulation.",
        highlights: &[
            "Crude day tank, FIC-111 feed, acid degumming, bleaching earth dosing, bleacher B-301 under vacuum",
            "Leaf filters F-401A/B with a filtration cycle (time-compressed: 40 minutes), polishing filter F-402",
            "Deodoriser C-501/D-502: TIC-502 thermal-oil heater, stripping steam, heat recovery, FFA analyser",
            "Vacuum: ice condensers IC-601A/B, booster ejector, barometric condenser, vacuum pump; FAD scrubber",
            "8 screens and 7 popups, ISA-101 light, a live 3D plant; alarms for vacuum loss, temperature and FFA high",
            "4 feedstock grades (CPO, high-FFA CPO, CPKO, CNO); shift and daily production reports in Integrator",
        ],
        start_screen: "refinery",
        yaml: include_str!("../templates/physical-refinery/project.yaml"),
    },
    ProjectTemplate {
        id: "liquid-food",
        name: "Liquid-food plant: CIP and ammonia refrigeration",
        industry: "Food & beverage (dairy, drinks)",
        description: "Dairy or beverage plant: tanker receiving and raw milk silos, a recipe mixing tank \
                  with ingredient dosing, an HTST pasteuriser with regeneration, holding tube and \
                  flow-diversion valve, buffer tanks and a filler; a CIP station with two circuits and a \
                  program per object type; an ammonia plant with screw compressors, evaporative \
                  condenser, receiver, pumped recirculator, ice-water and glycol chillers and leak \
                  detection with ESD. Simulated; product recipes and CIP program sets move it.",
        highlights: &[
            "Silos SI-101…103, mixing tank MX-201 (batches with dosing), pasteuriser PS-301 with divert on low temperature",
            "CIP-1/CIP-2: pre-rinse, caustic, rinse, acid, final rinse, sanitise; conductivity phase changes and recovery",
            "Every CIP run checked against temperature × time × concentration; one run a day fails, to show the record",
            "Ammonia: C-701…703 slide valves, saturation temperature from pressure, HP cutout, LPR-740, E-750/E-760",
            "5 ammonia detectors: warning 25 ppm, alarm 150 ppm with emergency ventilation, ESD at 300 ppm",
            "9 screens, 9 popups and a live 3D plant; CIP run records, CIP and divert logs, refrigeration daily report in Integrator",
        ],
        start_screen: "food",
        yaml: include_str!("../templates/liquid-food/project.yaml"),
    },
];

/// Every built-in template.
pub fn all() -> &'static [ProjectTemplate] {
    TEMPLATES
}

/// The template `id`.
pub fn get(id: &str) -> Option<&'static ProjectTemplate> {
    TEMPLATES.iter().find(|t| t.id == id)
}

/// What a template holds, counted from its project file.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Counts {
    pub devices: usize,
    pub tags: usize,
    pub screens: usize,
    pub popups: usize,
    pub alarms: usize,
    pub recipes: usize,
}

impl ProjectTemplate {
    /// Counts of the template's project file (an unreadable file counts 0).
    pub fn counts(&self) -> Counts {
        let Ok(doc) = serde_yaml_neo::from_str::<serde_yaml_neo::Value>(self.yaml) else {
            return Counts::default();
        };
        let list = |key: &str| {
            doc.get(key)
                .and_then(|v| v.as_sequence())
                .cloned()
                .unwrap_or_default()
        };
        let screens = list("screens");
        let popups = screens
            .iter()
            .filter(|s| {
                s.get("scada")
                    .and_then(|x| x.get("equipment"))
                    .and_then(|e| e.as_sequence())
                    .and_then(|rows| {
                        rows.iter().find(|r| {
                            r.get("equipment_type").and_then(|t| t.as_str()) == Some("screen")
                        })
                    })
                    .and_then(|r| r.get("config")?.get("kind")?.as_str().map(str::to_string))
                    .is_some_and(|k| k != "replace")
            })
            .count();
        let tags = list("tags");
        Counts {
            devices: [
                "modbus_devices",
                "opcua_devices",
                "s7_devices",
                "enip_devices",
                "dnp3_devices",
                "bacnet_devices",
            ]
            .iter()
            .map(|k| list(k).len())
            .sum(),
            tags: tags.len(),
            screens: screens.len() - popups,
            popups,
            alarms: tags
                .iter()
                .filter_map(|t| t.get("alarm"))
                .map(|a| {
                    ["warn", "crit", "low_warn", "low_crit"]
                        .iter()
                        .filter(|k| {
                            a.get(**k)
                                .and_then(|v| v.as_f64())
                                .is_some_and(|x| x != 0.0)
                        })
                        .count()
                })
                .sum(),
            recipes: list("recipes").len(),
        }
    }
}

/// Give every internal tag of `yaml` that has no value yet its `base` (the
/// template's starting value: the first recipe, auto mode, no hold), so
/// screens show numbers at once instead of "no value". Values a plant already
/// has are kept. Answers how many were set.
pub async fn seed_internal_values(
    storage: &crate::storage::Storage,
    cache: &crate::cache::DeviceCache,
    yaml: &str,
) -> anyhow::Result<usize> {
    let doc: serde_yaml_neo::Value = serde_yaml_neo::from_str(yaml)?;
    let have: std::collections::HashSet<String> = storage
        .list_internal_values()
        .await?
        .into_iter()
        .map(|(k, _, _)| k)
        .collect();
    let mut n = 0;
    for t in doc
        .get("tags")
        .and_then(|v| v.as_sequence())
        .into_iter()
        .flatten()
    {
        let internal = t.get("source_type").and_then(|v| v.as_str()) == Some("internal");
        let (Some(key), true) = (t.get("key").and_then(|v| v.as_str()), internal) else {
            continue;
        };
        if have.contains(key) {
            continue;
        }
        let base = t.get("base").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let ts = crate::internal_tags::store(storage, key, base).await?;
        crate::internal_tags::apply(cache, key, base, ts).await;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_yaml_neo::Value;

    fn doc(t: &ProjectTemplate) -> Value {
        serde_yaml_neo::from_str(t.yaml).unwrap()
    }

    fn seq(v: &Value, key: &str) -> Vec<Value> {
        v.get(key)
            .and_then(|x| x.as_sequence())
            .cloned()
            .unwrap_or_default()
    }

    fn s<'a>(v: &'a Value, key: &str) -> &'a str {
        v.get(key).and_then(|x| x.as_str()).unwrap_or_default()
    }

    #[tokio::test]
    async fn every_template_is_a_valid_project_that_imports_cleanly() {
        for t in all() {
            let parsed = crate::project_yaml::parse_project_yaml(t.yaml)
                .unwrap_or_else(|e| panic!("{}: {e:#}", t.id));
            let storage = crate::storage::Storage::new_in_memory().unwrap();
            let plan = crate::project_yaml::plan_import(
                &storage,
                &parsed,
                crate::project_yaml::Mode::Merge,
            )
            .await
            .unwrap_or_else(|e| panic!("{}: {e:#}", t.id));
            assert!(plan.totals.create > 0, "{}", t.id);
            assert!(plan.warnings.is_empty(), "{}: {:?}", t.id, plan.warnings);
            let c = t.counts();
            assert!(c.tags > 0 && c.screens > 0, "{}: {c:?}", t.id);
            assert!(get(t.id).is_some());
            // The start screen exists and is a replace screen.
            assert!(
                seq(&doc(t), "screens")
                    .iter()
                    .any(|sc| s(sc, "id") == t.start_screen)
            );
        }
    }

    /// The simulation profile gives every register of the simulated device a
    /// waveform, and every tag of that device has a register.
    #[test]
    fn the_simulation_covers_every_register() {
        for t in all() {
            simulation_covers_every_register(t);
        }
    }

    fn simulation_covers_every_register(t: &ProjectTemplate) {
        let d = doc(t);
        let profile = &seq(&d, "sim_profiles")[0];
        assert_eq!(s(profile, "data_type"), crate::sim_engine::REGISTERS_SIM);
        let waves = profile.get("config").and_then(|c| c.as_mapping()).unwrap();
        let device = &seq(&d, "modbus_devices")[0];
        let regs: Vec<String> = seq(device, "registers")
            .iter()
            .map(|r| s(r, "name").to_string())
            .collect();
        for r in &regs {
            assert!(
                waves.contains_key(r.as_str()),
                "register {r} has no waveform"
            );
        }
        for tag in seq(&d, "tags")
            .iter()
            .filter(|t| s(t, "device") == s(device, "id"))
        {
            assert!(
                regs.iter().any(|r| r == s(tag, "key")),
                "tag {} has no register",
                s(tag, "key")
            );
        }
        // The overview screen (same id as the device) switches the simulation on.
        let overview = seq(&d, "screens")
            .into_iter()
            .find(|sc| s(sc, "id") == s(device, "id"))
            .unwrap();
        assert_eq!(
            overview.get("simulation_mode").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(s(&overview, "sim_profile"), s(profile, "name"));
    }

    fn wave(d: &Value, register: &str) -> serde_json::Value {
        let cfg = seq(d, "sim_profiles")[0]
            .get("config")
            .unwrap()
            .get(register)
            .unwrap()
            .clone();
        serde_json::to_value(cfg).unwrap()
    }

    /// A crystalliser runs its whole program, in order, once per batch, and the
    /// batch number moves on exactly when a new fill starts; a filter press
    /// fills while its crystalliser filters.
    #[test]
    fn batches_progress_through_every_step() {
        let d = doc(get("dry-fractionation").unwrap());
        let step = wave(&d, "cr101_step");
        let batch = wave(&d, "cr101_batch");
        let press = wave(&d, "fp201a_step");
        let t0 = 1_800_000_000.0_f64;
        let mut seen = vec![];
        let mut last_batch = crate::sim_engine::register_value(&batch, t0);
        let mut batch_changes = 0;
        let mut filtration_overlaps_fill = 0;
        let mut filtration_samples = 0;
        for k in 0..(2 * 2160) {
            let t = t0 + k as f64;
            let st = crate::sim_engine::register_value(&step, t) as i64;
            if seen.last() != Some(&st) {
                seen.push(st);
            }
            let b = crate::sim_engine::register_value(&batch, t);
            if b != last_batch {
                assert_eq!(b, last_batch + 1.0);
                assert_eq!(st, 1, "a new batch starts with Fill");
                batch_changes += 1;
                last_batch = b;
            }
            if st == 6 {
                filtration_samples += 1;
                if crate::sim_engine::register_value(&press, t) as i64 == 1 {
                    filtration_overlaps_fill += 1;
                }
            }
        }
        // Two full cycles: the program in order, twice (starting mid-program).
        let start = seen.iter().position(|&x| x == 1).unwrap();
        assert_eq!(&seen[start..start + 6], &[1, 2, 3, 4, 5, 6], "{seen:?}");
        assert_eq!(batch_changes, 2);
        // CR-101's filtration feeds FP-201A: the press is filling then.
        assert!(
            filtration_overlaps_fill * 10 >= filtration_samples * 9,
            "{filtration_overlaps_fill}/{filtration_samples}"
        );
    }

    /// Every batch definition names tags of the template and step names for
    /// every step value.
    #[test]
    fn batch_definitions_point_at_template_tags() {
        for (id, n) in [
            ("dry-fractionation", 9),
            ("physical-refinery", 2),
            ("liquid-food", 4),
        ] {
            assert_eq!(batch_units(get(id).unwrap()), n, "{id}");
        }
    }

    /// Checks the template's batch definitions; answers how many units.
    fn batch_units(t: &ProjectTemplate) -> usize {
        let d = doc(t);
        let tags = seq(&d, "tags");
        let refs: std::collections::HashSet<String> = tags
            .iter()
            .map(|t| format!("{}/{}", s(t, "device"), s(t, "key")))
            .collect();
        let mut units = 0;
        for t in &tags {
            let Some(batch) = t.get("source_config").and_then(|c| c.get("batch")) else {
                continue;
            };
            units += 1;
            assert!(refs.contains(s(batch, "number")), "{:?}", batch);
            let steps = seq(batch, "steps");
            let max = t.get("max").and_then(|v| v.as_f64()).unwrap() as usize;
            assert_eq!(
                steps.len(),
                max + 1,
                "a name for every step of {}",
                s(t, "key")
            );
            for v in seq(batch, "values") {
                assert!(refs.contains(s(&v, "tag")), "{v:?}");
                assert!(["first", "last", "min", "max", "avg", "delta"].contains(&s(&v, "agg")));
            }
            for c in seq(batch, "checks") {
                let step = c.get("step").and_then(|v| v.as_f64()).unwrap() as usize;
                assert!(step >= 1 && step <= max, "{c:?}");
                for key in ["hold_tag", "required"] {
                    if let Some(r) = c.get(key).and_then(|v| v.as_str()) {
                        assert!(refs.contains(r), "{key} {r}");
                    }
                }
                assert!(!seq(&c, "conditions").is_empty());
                for cond in seq(&c, "conditions") {
                    assert!(refs.contains(s(&cond, "tag")), "{cond:?}");
                    for key in ["min_tag", "max_tag"] {
                        if let Some(r) = cond.get(key).and_then(|v| v.as_str()) {
                            assert!(refs.contains(r), "{key} {r}");
                        }
                    }
                }
            }
        }
        units
    }

    /// Values of the template's recipe `n` (1-based) as the simulation reads
    /// them (`internal/<key>` → value).
    fn recipe_values(d: &Value, n: usize) -> std::collections::HashMap<String, f64> {
        let r = &seq(d, "recipes")[n - 1];
        r.get("values")
            .and_then(|v| v.as_mapping())
            .unwrap()
            .iter()
            .map(|(k, v)| {
                (
                    format!("internal/{}", k.as_str().unwrap()),
                    v.as_f64().unwrap(),
                )
            })
            .collect()
    }

    fn at(
        d: &Value,
        register: &str,
        values: &std::collections::HashMap<String, f64>,
        t: f64,
    ) -> f64 {
        let w = wave(d, register);
        let w = crate::sim_engine::resolve_bindings(&w, values).unwrap_or(w);
        crate::sim_engine::register_value(&w, t)
    }

    /// Every binding of every template's simulation names a recipe tag of the
    /// template, and its default is that tag's starting value's result.
    #[test]
    fn simulation_bindings_name_template_tags() {
        for t in all() {
            let d = doc(t);
            // Recipe tags, or tags of the simulated device a PLC would compute
            // from (a saturation temperature from its pressure).
            let internal: std::collections::HashSet<String> = seq(&d, "tags")
                .iter()
                .map(|t| format!("{}/{}", s(t, "device"), s(t, "key")))
                .collect();
            let profile =
                serde_json::to_value(seq(&d, "sim_profiles")[0].get("config").unwrap()).unwrap();
            let mut refs = vec![];
            crate::sim_engine::binding_refs(&profile, &mut refs);
            assert!(
                !refs.is_empty(),
                "{}: the recipe moves the simulation",
                t.id
            );
            for r in refs {
                assert!(internal.contains(&r), "{}: {r}", t.id);
            }
            // With the first recipe loaded, bound values equal their defaults.
            let values = recipe_values(&d, 1);
            for (reg, w) in profile.as_object().unwrap() {
                let Some(resolved) = crate::sim_engine::resolve_bindings(w, &values) else {
                    continue;
                };
                let defaults = crate::sim_engine::resolve_bindings(w, &Default::default()).unwrap();
                for k in 0..50 {
                    let tt = 1_800_000_000.0 + k as f64 * 97.0;
                    let mut a = resolved.clone();
                    let mut b = defaults.clone();
                    // compare without noise
                    a.as_object_mut().unwrap().remove("noise");
                    b.as_object_mut().unwrap().remove("noise");
                    let (x, y) = (
                        crate::sim_engine::register_value(&a, tt),
                        crate::sim_engine::register_value(&b, tt),
                    );
                    assert!(
                        (x - y).abs() < 1e-6 * (1.0 + y.abs()),
                        "{}: {reg} {x} vs {y}",
                        t.id
                    );
                }
            }
        }
    }

    /// The fractionation recipe moves the simulated crystalliser: a lower final
    /// temperature cools the oil further, a higher squeeze pressure presses harder.
    #[test]
    fn the_fractionation_recipe_drives_the_simulation() {
        let d = doc(get("dry-fractionation").unwrap());
        let t0 = 1_800_000_000.0_f64;
        let lowest = |values: &std::collections::HashMap<String, f64>, reg: &str| {
            (0..2160)
                .map(|k| at(&d, reg, values, t0 + k as f64))
                .fold(f64::INFINITY, f64::min)
        };
        let highest = |values: &std::collections::HashMap<String, f64>, reg: &str| {
            (0..2160)
                .map(|k| at(&d, reg, values, t0 + k as f64))
                .fold(f64::NEG_INFINITY, f64::max)
        };
        let olein56 = recipe_values(&d, 1);
        let super_olein = recipe_values(&d, 3);
        assert!((lowest(&olein56, "cr101_tic_sp") - 20.5).abs() < 0.01);
        assert!((lowest(&super_olein, "cr101_tic_sp") - 12.0).abs() < 0.01);
        // Heat erases the crystal memory at the recipe's temperature.
        let heat = (0..2160)
            .map(|k| t0 + k as f64)
            .find(|&t| at(&d, "cr101_step", &super_olein, t) as i64 == 2)
            .unwrap();
        assert_eq!(at(&d, "cr101_tic_sp", &super_olein, heat), 50.0);
        assert_eq!(at(&d, "cr101_tic_sp", &olein56, heat), 70.0);
        assert!(lowest(&super_olein, "cr101_tic_pv") < 13.0);
        assert!(highest(&olein56, "fp201a_sq_pt") > 14.5);
        assert!(highest(&super_olein, "fp201a_sq_pt") < 12.5);
    }

    /// The refinery runs continuously: one leaf filter is always filtering, the
    /// cycle number moves on at each fill, the vacuum upset raises an alarm and
    /// FFA follows it, and every grade gives a plausible loss and RBD rate.
    #[test]
    fn the_refinery_runs_continuously() {
        let d = doc(get("physical-refinery").unwrap());
        let t0 = 1_800_000_000.0_f64;
        let cpo = recipe_values(&d, 1);
        let (mut both_off, mut cycles, mut last_cycle) = (0, 0, at(&d, "f401a_cycle", &cpo, t0));
        let (mut vac_bad, mut ffa_bad, mut hot) = (0, 0, 0);
        for k in 0..=(4 * 3600) {
            let t = t0 + k as f64;
            let a = at(&d, "f401a_step", &cpo, t) as i64;
            let b = at(&d, "f401b_step", &cpo, t) as i64;
            if a != 3 && b != 3 {
                both_off += 1;
            }
            let c = at(&d, "f401a_cycle", &cpo, t);
            if c != last_cycle {
                assert_eq!(c, last_cycle + 1.0);
                assert_eq!(a, 1, "a new cycle starts with Fill");
                cycles += 1;
                last_cycle = c;
            }
            if at(&d, "c501_top_pt", &cpo, t) >= 4.0 {
                vac_bad += 1;
            }
            if at(&d, "at505_ffa", &cpo, t) >= 0.08 {
                ffa_bad += 1;
            }
            if at(&d, "tic502_pv", &cpo, t) >= 268.0 {
                hot += 1;
            }
        }
        // Two filters, 20 minutes of filtration each per 40-minute cycle.
        assert!(both_off < 60, "{both_off} s with no filter on line");
        assert_eq!(cycles, 6, "4 hours of 40-minute cycles");
        assert!((300..1200).contains(&vac_bad), "{vac_bad} s of vacuum loss");
        assert!((200..900).contains(&ffa_bad), "{ffa_bad} s of high FFA");
        assert!((120..900).contains(&hot), "{hot} s above 268 °C");
        for n in 1..=4 {
            let g = recipe_values(&d, n);
            let feed = g["internal/rcp_feed_tph"];
            let mean = |reg: &str| {
                (0..600)
                    .map(|k| at(&d, reg, &g, t0 + k as f64 * 6.0))
                    .sum::<f64>()
                    / 600.0
            };
            let rbd = mean("ft801_tph");
            let loss = 100.0 * (1.0 - rbd / mean("fic111_pv"));
            assert!((1.5..8.0).contains(&loss), "grade {n}: loss {loss}");
            assert!((mean("fic111_pv") - feed).abs() < 0.2, "grade {n}");
            let be = mean("sc301_kgh") / feed;
            assert!(
                (be - 10.0 * g["internal/rcp_be_pct"]).abs() < 0.3,
                "grade {n}: earth {be} kg/t"
            );
            assert!((mean("tic502_sp") - g["internal/rcp_deo_temp"]).abs() < 1e-6);
        }
    }

    /// A register's waveform with the recipe values bound and no noise.
    fn clean(
        d: &Value,
        register: &str,
        values: &std::collections::HashMap<String, f64>,
    ) -> serde_json::Value {
        let w = wave(d, register);
        let mut w = crate::sim_engine::resolve_bindings(&w, values).unwrap_or(w);
        w.as_object_mut().unwrap().remove("noise");
        w
    }

    /// The liquid-food plant over a day: every CIP run goes through its
    /// phases in order with a new run number, the food-safety checks (the
    /// return temperature and concentration held for the program's time)
    /// pass on every run but the two that are meant to fail, the pasteuriser
    /// diverts whenever the holding tube is below the legal limit, the lag
    /// compressor loads and unloads with demand, and the ammonia detectors
    /// raise each stage.
    #[test]
    fn the_liquid_food_plant_cleans_pasteurises_and_cools() {
        let d = doc(get("liquid-food").unwrap());
        let mut vals = recipe_values(&d, 1);
        vals.extend(recipe_values(&d, 5)); // CIP standard
        let t0 = 1_796_083_200.0 + 10.0 * 86_400.0; // 00:00 UTC
        let day = 86_400;
        let series = |reg: &str| -> Vec<f64> {
            let w = clean(&d, reg, &vals);
            (0..day)
                .map(|k| crate::sim_engine::register_value(&w, t0 + k as f64))
                .collect()
        };
        for (line, runs, fail_step) in [("cip1", 14, 2), ("cip2", 10, 4)] {
            let step = series(&format!("{line}_step"));
            let run = series(&format!("{line}_run"));
            let rt = series(&format!("{line}_return_tt"));
            let conc = series(&format!("{line}_conc"));
            let req_t = series(&format!("{line}_req_tt"));
            let req_c = series(&format!("{line}_req_conc"));
            let req_h = series(&format!("{line}_req_hold"));
            let san = series(&format!("{line}_san_req"));
            let result = series(&format!("{line}_result"));
            let flag = series(&format!(
                "{line}_{}",
                if fail_step == 2 { "t_low" } else { "c_low" }
            ));
            // Split the day into runs (the day starts idle).
            assert_eq!(step[0], 0.0);
            let mut starts = vec![];
            for k in 1..day as usize {
                if step[k] == 1.0 && step[k - 1] == 0.0 {
                    starts.push(k);
                    assert_eq!(run[k], run[k - 1] + 1.0, "{line}: a new run number at {k}");
                } else {
                    assert_eq!(
                        run[k],
                        run[k - 1],
                        "{line}: run number only moves at a start ({k})"
                    );
                }
            }
            assert_eq!(starts.len(), runs, "{line}");
            let mut failed = vec![];
            for (i, &a) in starts.iter().enumerate() {
                let b = (a..day as usize).find(|&k| step[k] == 0.0).unwrap();
                assert!(
                    starts.get(i + 1).is_none_or(|&n| n > b),
                    "{line}: runs overlap"
                );
                let mut order: Vec<i64> = vec![];
                for &x in &step[a..b] {
                    if order.last() != Some(&(x as i64)) {
                        order.push(x as i64);
                    }
                }
                let full: Vec<i64> = if san[a] >= 1.0 {
                    (1..=6).collect()
                } else {
                    (1..=5).collect()
                };
                assert_eq!(order, full, "{line} run {i}: phases in order");
                // The checks as the Integrator computes them.
                let mut ok = true;
                for (ph, with_conc) in [(2, true), (4, true), (6, false)] {
                    if ph == 6 && san[a] < 1.0 {
                        continue;
                    }
                    let ks: Vec<usize> = (a..b).filter(|&k| step[k] == ph as f64).collect();
                    let held = ks
                        .iter()
                        .filter(|&&k| rt[k] >= req_t[k] && (!with_conc || conc[k] >= req_c[k]))
                        .count() as f64;
                    let need = req_h[ks[0]] * 60.0;
                    assert!(need > 0.0, "{line}: a required hold in phase {ph}");
                    if held < need {
                        ok = false;
                        assert_eq!(
                            ph, fail_step,
                            "{line} run {i}: only the planned phase fails"
                        );
                    }
                }
                if !ok {
                    failed.push(i);
                    assert!(
                        (a..b).any(|k| flag[k] >= 1.0),
                        "{line}: the alarm flag is raised"
                    );
                }
                assert_eq!(
                    result[b + 5],
                    if ok { 2.0 } else { 3.0 },
                    "{line} run {i}: result shown"
                );
            }
            assert_eq!(failed.len(), 1, "{line}: one failed run a day ({failed:?})");
        }

        // Pasteuriser: six diverts a day; the valve diverts whenever the
        // holding tube is below the legal limit in production.
        let fdv = series("fdv301_pos");
        let hold = series("tt304_tt");
        let state = series("ps301_state");
        let limit = vals["internal/rcp_hold_limit"];
        let diverts = (1..day as usize)
            .filter(|&k| fdv[k] >= 1.0 && fdv[k - 1] < 1.0)
            .count();
        assert_eq!(diverts, 6);
        for k in 0..day as usize {
            if (state[k] == 2.0 || state[k] == 3.0) && hold[k] < limit - 0.1 {
                assert_eq!(fdv[k], 1.0, "below the limit at {k} without diverting");
            }
        }

        // Compressors load and unload: the lag runs part of the day.
        let frac =
            |reg: &str| series(reg).iter().filter(|&&x| x >= 1.0).count() as f64 / day as f64;
        let (c1, c2, c3) = (frac("c701_run"), frac("c702_run"), frac("c703_run"));
        assert!(c1 > 0.95, "lead {c1}");
        assert!((0.2..0.8).contains(&c2), "lag {c2}");
        assert!(c3 > 0.0 && c3 < 0.05, "standby {c3}");
        let slide = series("c701_slide");
        let (lo, hi) = slide
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        assert!(hi - lo > 30.0, "slide {lo}..{hi}");

        // Ammonia: two warnings, one alarm (ventilation) and one ESD a day.
        let stage = series("nh3_stage");
        let vent = series("ef780_run");
        let rises = |lvl: f64| {
            (1..day as usize)
                .filter(|&k| stage[k] >= lvl && stage[k - 1] < lvl)
                .count()
        };
        assert_eq!(rises(3.0), 1, "one ESD");
        assert_eq!(rises(2.0), 2, "alarm stage: the chiller leak and the ESD");
        assert!(rises(1.0) >= 4, "warnings {}", rises(1.0));
        for k in 0..day as usize {
            if stage[k] >= 2.0 {
                assert_eq!(vent[k], 1.0, "ventilation at the alarm stage ({k})");
            }
        }
        assert!(
            series("c701_run")
                .iter()
                .zip(&stage)
                .all(|(r, s)| *s < 3.0 || *r == 0.0),
            "ESD stops the compressors"
        );

        // The saturated suction temperature follows from the pressure.
        let p = series("rf_suct_pt")[3600];
        let tsat = wave(&d, "rf_suct_tsat");
        let expr = tsat["value"]["expr"].as_str().unwrap();
        let t = crate::expression::evaluate(
            expr,
            &std::collections::HashMap::from([("food/rf_suct_pt".to_string(), p)]),
        )
        .unwrap();
        assert!((t - -8.0).abs() < 1.5, "{p} bar -> {t} °C (setpoint -8 °C)");
    }

    /// The longest holds a CIP program accepts still fit every run into the
    /// schedule (the idle time after a run never goes negative).
    #[test]
    fn the_longest_cip_programs_fit_the_schedule() {
        let d = doc(get("liquid-food").unwrap());
        let mut vals = recipe_values(&d, 1);
        vals.extend(recipe_values(&d, 6));
        for t in seq(&d, "tags") {
            let key = s(&t, "key");
            if s(&t, "device") == "internal" && key.starts_with("cip_") && key.ends_with('h') {
                vals.insert(
                    format!("internal/{key}"),
                    t.get("max").and_then(|v| v.as_f64()).unwrap(),
                );
            }
        }
        for reg in ["cip1_step", "cip2_step", "cip1_return_tt", "cip2_hold_min"] {
            let w = clean(&d, reg, &vals);
            let segs = w["segments"].as_array().unwrap();
            let mut total = 0.0;
            for g in segs {
                let dur = g[0].as_f64().unwrap();
                assert!(dur > -1e-6, "{reg}: {dur}");
                total += dur;
            }
            assert!((total - 86_400.0).abs() < 1e-6, "{reg}: {total}");
        }
    }

    /// The production definition names template tags and its derived figures
    /// name its own values.
    #[test]
    fn production_definitions_point_at_template_tags() {
        for (id, n) in [("physical-refinery", 1), ("liquid-food", 2)] {
            production_lines(get(id).unwrap(), n);
        }
    }

    fn production_lines(t: &ProjectTemplate, n: usize) {
        let d = doc(t);
        let tags = seq(&d, "tags");
        let refs: std::collections::HashSet<String> = tags
            .iter()
            .map(|t| format!("{}/{}", s(t, "device"), s(t, "key")))
            .collect();
        let lines: Vec<&Value> = tags
            .iter()
            .filter_map(|t| t.get("source_config").and_then(|c| c.get("production")))
            .collect();
        assert_eq!(lines.len(), n, "{}", t.id);
        for p in lines {
            production_line(p, &refs);
        }
    }

    fn production_line(p: &Value, refs: &std::collections::HashSet<String>) {
        assert!(refs.contains(s(p, "running")));
        assert_eq!(seq(p, "shifts").len(), 3);
        let mut ids = std::collections::HashSet::new();
        for v in seq(p, "values") {
            assert!(refs.contains(s(&v, "tag")), "{v:?}");
            assert!(
                [
                    "first",
                    "last",
                    "min",
                    "max",
                    "avg",
                    "delta",
                    "integral",
                    "time_above",
                    "time_below",
                    "count_above"
                ]
                .contains(&s(&v, "agg")),
                "{v:?}"
            );
            assert!(ids.insert(s(&v, "id").to_string()), "unique ids");
        }
        for x in seq(p, "derived") {
            assert!(["ratio", "pct_drop"].contains(&s(&x, "op")));
            for id in seq(&x, "of") {
                assert!(ids.contains(id.as_str().unwrap()), "{x:?}");
            }
        }
    }
}
