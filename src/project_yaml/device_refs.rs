//! Device names in tag refs of S7, OPC UA, EtherNet/IP and Voltrus PLC tags.
//!
//! The database stores a tag of these protocols with its device's numeric id
//! as `device_id` (`storage::schema::device_refs` repairs older rows at
//! start), so its ref is `<id>/<key>`, the form the web client, the native
//! console and the write path look tags up by. A project file may name the
//! device instead (`device: PLC_MIX`, `{PLC_MIX/lt101}`): the InTouch tag
//! import and window conversion write it that way, since the id is not known
//! before the import. The import rewrites such names to ids, so a screen
//! bound to `PLC_MIX/lt101` shows the tag's value at once.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rusqlite::Connection;
use serde_yaml_neo::{Mapping, Value};

/// Data source type and the project section (and table) of its devices.
pub(super) const PROTOCOLS: [(&str, &str); 4] = [
    ("s7", "s7_devices"),
    ("opcua", "opcua_devices"),
    ("enip", "enip_devices"),
    (crate::voltrus_plc::SOURCE_TYPE, "voltrus_plc_devices"),
];

/// Sections never rewritten: the devices themselves and script sources.
const SKIP: [&str; 5] = [
    "s7_devices",
    "opcua_devices",
    "enip_devices",
    "voltrus_plc_devices",
    "scripts",
];

/// A protocol device by name: its data source type and numeric id.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Device {
    source_type: &'static str,
    id: i64,
}

/// Devices of the protocols in the database, by name. Names given to more
/// than one device, and numeric names (they read as ids), are left out.
pub(super) fn devices(conn: &Connection) -> Result<HashMap<String, Device>> {
    let mut out: HashMap<String, Device> = HashMap::new();
    let mut shared: HashSet<String> = HashSet::new();
    for (source_type, table) in PROTOCOLS {
        let exists: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |r| r.get(0),
        )?;
        if !exists {
            continue;
        }
        let mut stmt = conn.prepare(&format!("SELECT id, name FROM {table}"))?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (id, name) = row?;
            if name.is_empty() || name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if out
                .insert(name.clone(), Device { source_type, id })
                .is_some()
            {
                shared.insert(name);
            }
        }
    }
    for name in shared {
        out.remove(&name);
    }
    Ok(out)
}

/// `name/key` → `id/key` for every tag of `devices`: the tags the database
/// has on the device (stored under its id or, before the start-up repair,
/// its name) and the project's tags that name it.
fn ref_map(
    conn: &Connection,
    sections: &HashMap<&str, Vec<&Mapping>>,
    devices: &HashMap<String, Device>,
) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT key FROM data_sources WHERE source_type = ?1 AND (device_id = ?2 OR device_id = ?3)",
    )?;
    for (name, d) in devices {
        let id = d.id.to_string();
        let keys = stmt.query_map(rusqlite::params![d.source_type, id, name], |r| {
            r.get::<_, String>(0)
        })?;
        for key in keys {
            let key = key?;
            map.insert(format!("{name}/{key}"), format!("{id}/{key}"));
        }
    }
    for tag in sections.get("tags").into_iter().flatten() {
        let device = str_of(tag, "device");
        if let Some(d) = devices.get(device)
            && str_of(tag, "source_type") == d.source_type
        {
            let key = str_of(tag, "key");
            map.insert(format!("{device}/{key}"), format!("{}/{key}", d.id));
        }
    }
    Ok(map)
}

fn str_of<'a>(m: &'a Mapping, k: &str) -> &'a str {
    m.get(k).and_then(Value::as_str).unwrap_or_default()
}

/// The new ref for `reference` (`#n` suffix kept), if it names a device.
fn rename(map: &HashMap<String, String>, reference: &str) -> Option<String> {
    let (base, suffix) = match reference.rsplit_once('#') {
        Some((b, n)) if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => {
            (b, &reference[b.len()..])
        }
        _ => (reference, ""),
    };
    map.get(base).map(|new| format!("{new}{suffix}"))
}

/// Rewrite refs in a value: whole strings that are a ref, and `{ref}` inside
/// expressions. Returns whether anything changed.
fn rewrite_value(v: &mut Value, map: &HashMap<String, String>) -> bool {
    match v {
        Value::String(s) => {
            if let Some(new) = rename(map, s) {
                *s = new;
                return true;
            }
            if s.contains('{')
                && let Some(new) = super::binding_refs::rewrite_expr(s, &|r| rename(map, r))
            {
                *s = new;
                return true;
            }
            false
        }
        Value::Sequence(items) => {
            let mut changed = false;
            for item in items {
                changed |= rewrite_value(item, map);
            }
            changed
        }
        Value::Mapping(m) => rewrite_mapping(m, map),
        Value::Tagged(t) => rewrite_value(&mut t.value, map),
        _ => false,
    }
}

fn rewrite_mapping(m: &mut Mapping, map: &HashMap<String, String>) -> bool {
    let mut changed = false;
    for (_, v) in m.iter_mut() {
        changed |= rewrite_value(v, map);
    }
    changed
}

/// Rewrite device names to ids in `entities` (section name, entity): the
/// `device` of a tag on one of `devices`, and every ref to such a tag.
/// Returns how many entities changed.
pub(super) fn normalise(
    conn: &Connection,
    devices: &HashMap<String, Device>,
    entities: &mut [(&str, &mut Mapping)],
) -> Result<usize> {
    if devices.is_empty() {
        return Ok(0);
    }
    let map = {
        let mut sections: HashMap<&str, Vec<&Mapping>> = HashMap::new();
        for (section, e) in entities.iter() {
            sections.entry(*section).or_default().push(&**e);
        }
        ref_map(conn, &sections, devices)?
    };
    let mut changed = 0;
    for (section, e) in entities.iter_mut() {
        if SKIP.contains(section) {
            continue;
        }
        let mut touched = false;
        if *section == "tags" {
            let device = str_of(e, "device").to_string();
            if let Some(d) = devices.get(&device)
                && str_of(e, "source_type") == d.source_type
            {
                e.insert(Value::from("device"), Value::from(d.id.to_string()));
                touched = true;
            }
        }
        if !map.is_empty() {
            touched |= rewrite_mapping(e, &map);
        }
        if touched {
            changed += 1;
        }
    }
    Ok(changed)
}
