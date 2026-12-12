//! Tests against the synthetic export in tests/fixtures/intouch (hand-written
//! names in the DBDump column layout).

use super::*;
use crate::import_intouch::report::{NoteKind, SkipReason};

const DB: &str = include_str!("../../tests/fixtures/intouch/DB.CSV");
const DDE: &str = include_str!("../../tests/fixtures/intouch/dde.cfg");

fn tag<'a>(c: &'a Conversion, key: &str) -> &'a serde_yaml_neo::Mapping {
    c.doc
        .entities("tags")
        .iter()
        .find(|t| t.get("key").and_then(|v| v.as_str()) == Some(key))
        .unwrap_or_else(|| panic!("no tag {key}"))
}

fn get<'a>(m: &'a serde_yaml_neo::Mapping, path: &[&str]) -> Option<&'a serde_yaml_neo::Value> {
    let mut cur = m.get(path[0])?;
    for p in &path[1..] {
        cur = cur.as_mapping()?.get(*p)?;
    }
    Some(cur)
}

fn f(m: &serde_yaml_neo::Mapping, path: &[&str]) -> Option<f64> {
    get(m, path).and_then(|v| v.as_f64())
}

fn skipped(c: &Conversion, reason: SkipReason) -> Vec<&str> {
    c.report
        .skipped
        .iter()
        .filter(|s| s.reason == reason)
        .map(|s| s.tag.as_str())
        .collect()
}

fn noted(c: &Conversion, kind: NoteKind) -> Vec<&str> {
    c.report
        .notes
        .iter()
        .filter(|n| n.kind == kind)
        .map(|n| n.subject.as_str())
        .collect()
}

#[test]
fn counts_of_the_fixture() {
    let c = convert(DB, Some(DDE), &Options::default()).unwrap();
    let i = &c.report.imported;
    assert_eq!(i.tags.get("s7"), Some(&9));
    assert_eq!(i.tags.get("modbus"), Some(&4));
    assert_eq!(i.tags.get("opcua"), Some(&1));
    assert_eq!(i.tags.get("internal"), Some(&3));
    assert_eq!(i.devices.get("s7"), Some(&3));
    assert_eq!(i.devices.get("modbus"), Some(&1));
    assert_eq!(i.devices.get("opcua"), Some(&1));
    assert_eq!((i.alarms_critical, i.alarms_warning), (3, 3));
    assert_eq!(i.historised, 4);
    assert_eq!(i.not_historised, 13);
    assert_eq!(i.scaled, 2);
    assert_eq!(i.writable, 0);
    assert_eq!(c.report.skipped.len(), 16);
    let by = c.report.skipped_by_reason();
    assert_eq!(by[&SkipReason::TextTag], 2);
    assert_eq!(by[&SkipReason::IndirectTag], 2);
    assert_eq!(by[&SkipReason::InTouchOnlyType], 3);
    assert_eq!(by[&SkipReason::TypeMismatch], 2);
    assert_eq!(skipped(&c, SkipReason::GalaxyReference), ["GALAXY_BIT"]);
    assert_eq!(
        skipped(&c, SkipReason::InTouchViewReference),
        ["REMOTE_LAMP"]
    );
    assert_eq!(skipped(&c, SkipReason::HistoricalLogAccess), ["HIST_VALUE"]);
    assert_eq!(skipped(&c, SkipReason::UnsupportedIoServer), ["SHEET_CELL"]);
    assert_eq!(skipped(&c, SkipReason::UnknownAccessName), ["LOST_BIT"]);
    assert_eq!(skipped(&c, SkipReason::UnsupportedItem), ["ODD_ITEM"]);
    assert_eq!(skipped(&c, SkipReason::NoItem), ["NO_ITEM"]);
    assert_eq!(c.report.source_sections["IODisc"], 11);
}

#[test]
fn dde_cfg_supplies_access_names_the_dump_lacks() {
    let without = convert(DB, None, &Options::default()).unwrap();
    assert!(skipped(&without, SkipReason::UnknownAccessName).contains(&"LINE2_RUN"));
    let with = convert(DB, Some(DDE), &Options::default()).unwrap();
    assert!(!skipped(&with, SkipReason::UnknownAccessName).contains(&"LINE2_RUN"));
}

#[test]
fn s7_tags_carry_address_type_and_scaling() {
    let c = convert(DB, Some(DDE), &Options::default()).unwrap();
    let s7 = c.doc.entities("s7_devices");
    let plc1 = s7
        .iter()
        .find(|d| d.get("name").and_then(|v| v.as_str()) == Some("PLC1"))
        .unwrap();
    // No address given: the device is created disabled, waiting for its IP.
    assert_eq!(plc1.get("enabled").and_then(|v| v.as_bool()), Some(false));
    let tags = plc1.get("tags").unwrap().as_sequence().unwrap();
    let raw = tags
        .iter()
        .map(|t| t.as_mapping().unwrap())
        .find(|t| t.get("name").and_then(|v| v.as_str()) == Some("tt_101_raw"))
        .unwrap();
    assert_eq!(
        raw.get("tag_address").and_then(|v| v.as_str()),
        Some("DB20.DBW0")
    );
    assert_eq!(raw.get("data_type").and_then(|v| v.as_str()), Some("int"));
    assert_eq!(f(raw, &["scaling", "raw_max"]), Some(27648.0));
    assert_eq!(f(raw, &["scaling", "eng_max"]), Some(150.0));
    assert_eq!(
        get(raw, &["scaling", "clamp"]).and_then(|v| v.as_bool()),
        Some(true)
    );
    // Equal raw and EU ranges are no scaling at all.
    let count = tags
        .iter()
        .map(|t| t.as_mapping().unwrap())
        .find(|t| t.get("name").and_then(|v| v.as_str()) == Some("batch_count"))
        .unwrap();
    assert!(count.get("scaling").is_none());
    assert!(noted(&c, NoteKind::SquareRootConversion).contains(&"FT_302"));
    assert!(noted(&c, NoteKind::Renamed).contains(&"TT-101.RAW"));
    assert!(noted(&c, NoteKind::DeviceNeedsAddress).contains(&"PLC1"));
}

#[test]
fn tag_fields_alarms_and_history() {
    let c = convert(DB, Some(DDE), &Options::default()).unwrap();
    let raw = tag(&c, "tt_101_raw");
    assert_eq!(raw.get("device").and_then(|v| v.as_str()), Some("PLC1"));
    assert_eq!(
        raw.get("name").and_then(|v| v.as_str()),
        Some("Feed temperature")
    );
    assert_eq!(raw.get("unit").and_then(|v| v.as_str()), Some("°C"));
    assert_eq!(f(raw, &["max"]), Some(150.0));
    assert_eq!(
        get(raw, &["source_config", "intouch_tag"]).and_then(|v| v.as_str()),
        Some("TT-101.RAW")
    );
    assert_eq!(
        get(raw, &["source_config", "tag"]).and_then(|v| v.as_str()),
        Some("tt_101_raw")
    );
    assert_eq!(f(raw, &["source_config", "history_deadband"]), Some(0.5));

    let trip = tag(&c, "p101_trip");
    assert_eq!(f(trip, &["alarm", "crit"]), Some(1.0));
    assert_eq!(
        get(trip, &["alarm", "action"]).and_then(|v| v.as_str()),
        Some("Reset the overload relay at MCC-1")
    );
    assert_eq!(
        get(trip, &["source_config", "history_enabled"]).and_then(|v| v.as_bool()),
        Some(false)
    );
    // Alarm on 0 with priority 300: a low warning.
    let lsl = tag(&c, "lsl_201");
    assert_eq!(f(lsl, &["alarm", "low_warn"]), Some(0.0));
    assert!(get(lsl, &["alarm", "crit"]).is_none_or(|v| v.as_f64() == Some(0.0)));

    // HiHi (10) and Hi (20) are both critical: split, outer one critical.
    let pt = tag(&c, "pt_301");
    assert_eq!(f(pt, &["alarm", "crit"]), Some(14.0));
    assert_eq!(f(pt, &["alarm", "warn"]), Some(12.0));
    assert_eq!(f(pt, &["alarm", "low_warn"]), Some(1.0));
    assert_eq!(f(pt, &["alarm", "deadband"]), Some(0.2));
    assert!(noted(&c, NoteKind::AlarmLevelsSplit).contains(&"PT_301"));
    assert!(noted(&c, NoteKind::AlarmInhibitor).contains(&"M_BIT"));
    assert!(noted(&c, NoteKind::DeviationOrRateAlarm).contains(&"OPC_LEVEL"));
    // Read/write in InTouch, read-only here unless asked.
    assert!(pt.get("write").is_none());
    assert_eq!(noted(&c, NoteKind::WriteAccessDropped).len(), 1);

    let shift = tag(&c, "shift_no");
    assert_eq!(
        shift.get("source_type").and_then(|v| v.as_str()),
        Some("internal")
    );
    assert_eq!(
        shift.get("device").and_then(|v| v.as_str()),
        Some("internal")
    );
    assert!(noted(&c, NoteKind::InitialValue).contains(&"SHIFT_NO"));
}

#[test]
fn modbus_and_opc_mapping() {
    let c = convert(DB, Some(DDE), &Options::default()).unwrap();
    let meter = &c.doc.entities("modbus_devices")[0];
    assert_eq!(meter.get("id").and_then(|v| v.as_str()), Some("meter"));
    let regs = meter.get("registers").unwrap().as_sequence().unwrap();
    let find = |name: &str| {
        regs.iter()
            .map(|r| r.as_mapping().unwrap())
            .find(|r| r.get("name").and_then(|v| v.as_str()) == Some(name))
            .unwrap()
    };
    let kw = find("kw_total");
    assert_eq!(
        kw.get("register_type").and_then(|v| v.as_str()),
        Some("float32")
    );
    assert_eq!(f(kw, &["address"]), Some(0.0));
    let hz = find("hz");
    assert_eq!(f(hz, &["scale"]), Some(0.01));
    assert_eq!(f(hz, &["address"]), Some(2.0));
    let coil = find("vfd_fault");
    assert_eq!(
        coil.get("register_area").and_then(|v| v.as_str()),
        Some("coil")
    );
    assert!(noted(&c, NoteKind::ModbusOffsetScaling).contains(&"TEMP_OFFSET"));

    let gw = &c.doc.entities("opcua_devices")[0];
    let node = gw.get("nodes").unwrap().as_sequence().unwrap()[0]
        .as_mapping()
        .unwrap();
    assert_eq!(
        node.get("node_id").and_then(|v| v.as_str()),
        Some("ns=2;s=Channel1.Device1.Level")
    );
    assert!(noted(&c, NoteKind::OpcNodeId).contains(&"OPC_LEVEL"));
    assert!(noted(&c, NoteKind::OpcScaling).contains(&"OPC_LEVEL"));
}

#[test]
fn options_change_severity_addresses_and_write_access() {
    let opts = Options {
        critical_max_priority: 20,
        keep_write_access: true,
        devices: BTreeMap::from([(
            "plc1".to_string(),
            DeviceAddress::parse("10.0.0.10,rack=0,slot=2").unwrap(),
        )]),
        ..Options::default()
    };
    let c = convert(DB, Some(DDE), &opts).unwrap();
    // M_BIT has priority 50: a warning now.
    assert_eq!(f(tag(&c, "m_bit"), &["alarm", "warn"]), Some(1.0));
    let plc1 = c
        .doc
        .entities("s7_devices")
        .iter()
        .find(|d| d.get("name").and_then(|v| v.as_str()) == Some("PLC1"))
        .unwrap();
    assert_eq!(
        plc1.get("url").and_then(|v| v.as_str()),
        Some("10.0.0.10:102")
    );
    assert_eq!(f(plc1, &["slot"]), Some(2.0));
    assert_eq!(plc1.get("enabled").and_then(|v| v.as_bool()), Some(true));
    let pt = tag(&c, "pt_301");
    assert_eq!(
        get(pt, &["write", "writable"]).and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(f(pt, &["write", "max"]), Some(16.0));
    // A read-only InTouch tag stays read-only.
    assert!(tag(&c, "p101_run").get("write").is_none());
    assert!(noted(&c, NoteKind::WriteAccessDropped).is_empty());
}

#[test]
fn one_screen_per_group_split_into_pages() {
    let opts = Options {
        screen_max_tags: 3,
        ..Options::default()
    };
    let c = convert(DB, Some(DDE), &opts).unwrap();
    let screens = c.doc.entities("screens");
    let names: Vec<&str> = screens
        .iter()
        .filter_map(|s| s.get("name").and_then(|v| v.as_str()))
        .collect();
    assert!(names.contains(&"Imported: PLC1 DB10"), "{names:?}");
    assert!(
        names.contains(&"Imported: Memory tags (1/1)") || names.contains(&"Imported: Memory tags")
    );
    let total: usize = screens
        .iter()
        .map(|s| {
            s.get("tags")
                .and_then(|v| v.as_sequence())
                .map_or(0, Vec::len)
        })
        .sum();
    assert_eq!(total, c.report.imported.tag_total());
    assert!(screens.iter().all(|s| {
        s.get("tags")
            .and_then(|v| v.as_sequence())
            .map_or(0, Vec::len)
            <= 3
    }));
    assert_eq!(c.report.imported.screens, screens.len());
}

#[test]
fn the_report_renders() {
    let c = convert(DB, Some(DDE), &Options::default()).unwrap();
    let md = c.report.to_markdown();
    assert!(md.contains("## Skipped (16)"));
    assert!(md.contains("GALAXY_BIT"));
    let json = c.report.to_json();
    assert_eq!(json["skipped_by_reason"]["galaxy_reference"]["count"], 1);
    assert_eq!(json["imported"]["tag_total"], 17);
}

#[test]
fn device_addresses_parse() {
    let a = DeviceAddress::parse("192.168.0.5:1102,rack=0,slot=3").unwrap();
    assert_eq!(
        (a.host.as_str(), a.port, a.rack, a.slot),
        ("192.168.0.5", Some(1102), Some(0), Some(3))
    );
    let a = DeviceAddress::parse("opc.tcp://gw:4840").unwrap();
    assert_eq!(a.host, "opc.tcp://gw:4840");
    assert_eq!(
        DeviceAddress::parse("10.0.0.2,unit=7").unwrap().unit_id,
        Some(7)
    );
    assert!(DeviceAddress::parse("10.0.0.2,colour=red").is_err());
    assert!(DeviceAddress::parse("").is_err());
}

/// The generated project applies to an empty database: S7 tags keep their
/// scaling, tags their history settings, and the import is idempotent.
#[cfg(feature = "s7")]
#[tokio::test]
async fn the_project_applies_and_reapplies_cleanly() {
    let opts = Options {
        devices: BTreeMap::from([(
            "PLC1".to_string(),
            DeviceAddress::parse("127.0.0.1").unwrap(),
        )]),
        ..Options::default()
    };
    let c = convert(DB, Some(DDE), &opts).unwrap();
    let storage = crate::storage::Storage::new_in_memory().unwrap();
    let plan = crate::project_yaml::plan_import(&storage, &c.doc, crate::project_yaml::Mode::Merge)
        .await
        .unwrap();
    assert!(plan.totals.create > 0);
    crate::project_yaml::apply_import(&storage, &c.doc, crate::project_yaml::Mode::Merge)
        .await
        .unwrap();

    let devices = storage.list_s7_devices().await.unwrap();
    let plc1 = devices.iter().find(|d| d.name == "PLC1").unwrap();
    let rows = storage.list_s7_tags(plc1.id).await.unwrap();
    let raw = rows.iter().find(|r| r.name == "tt_101_raw").unwrap();
    let scaling = raw.scaling.expect("scaling stored");
    assert_eq!((scaling.raw_max, scaling.eng_max), (27648.0, 150.0));
    let configs = storage.get_all_s7_device_configs().await.unwrap();
    let cfg = configs
        .iter()
        .find(|c| c.id == format!("s7_{}", plc1.id))
        .unwrap();
    let t = cfg
        .tags
        .iter()
        .find(|t| t.name.as_deref() == Some("tt_101_raw"))
        .unwrap();
    assert_eq!(t.scaling, Some(scaling));

    // Applying the same file again changes nothing.
    let again =
        crate::project_yaml::plan_import(&storage, &c.doc, crate::project_yaml::Mode::Merge)
            .await
            .unwrap();
    let changed: Vec<String> = again
        .changes
        .iter()
        .map(|ch| format!("{} {}", ch.section, ch.key))
        .collect();
    assert!(changed.is_empty(), "{changed:?}");
}

#[cfg(feature = "s7")]
#[test]
fn a_project_with_a_degenerate_scaling_is_invalid() {
    let doc = crate::project_yaml::parse_project_yaml(
        "format: voltrus-project/1\ns7_devices:\n- name: PLC\n  url: 10.0.0.1:102\n  tags:\n  \
         - {name: a, tag_address: DB1.DBW0, data_type: int, scaling: {raw_min: 0, raw_max: 0, eng_min: 0, eng_max: 10}}\n",
    )
    .unwrap();
    let issues = crate::project_yaml::validate_doc(&doc, None, false);
    assert!(
        issues
            .iter()
            .any(|i| i.severity == Severity::Error && i.at == "s7_devices[PLC].tags[a].scaling"),
        "{issues:?}"
    );
}
