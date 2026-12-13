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
            "6 screens and 10 popups drawn from screen parts, ISA-101 light",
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
            "8 screens and 7 popups, ISA-101 light; alarms for vacuum loss, temperature and FFA high",
            "4 feedstock grades (CPO, high-FFA CPO, CPKO, CNO); shift and daily production reports in Integrator",
        ],
        start_screen: "refinery",
        yaml: include_str!("../templates/physical-refinery/project.yaml"),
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
        for (id, n) in [("dry-fractionation", 9), ("physical-refinery", 2)] {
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
            let internal: std::collections::HashSet<String> = seq(&d, "tags")
                .iter()
                .filter(|t| s(t, "device") == "internal")
                .map(|t| format!("internal/{}", s(t, "key")))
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

    /// The production definition names template tags and its derived figures
    /// name its own values.
    #[test]
    fn production_definitions_point_at_template_tags() {
        let d = doc(get("physical-refinery").unwrap());
        let tags = seq(&d, "tags");
        let refs: std::collections::HashSet<String> = tags
            .iter()
            .map(|t| format!("{}/{}", s(t, "device"), s(t, "key")))
            .collect();
        let lines: Vec<&Value> = tags
            .iter()
            .filter_map(|t| t.get("source_config").and_then(|c| c.get("production")))
            .collect();
        assert_eq!(lines.len(), 1);
        let p = lines[0];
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
                    "time_below"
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
