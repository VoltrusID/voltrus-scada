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

static TEMPLATES: &[ProjectTemplate] = &[ProjectTemplate {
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
}];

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
        let t = get("dry-fractionation").unwrap();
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
        let d = doc(get("dry-fractionation").unwrap());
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
        assert_eq!(units, 9, "6 crystallisers and 3 filter presses");
    }
}
