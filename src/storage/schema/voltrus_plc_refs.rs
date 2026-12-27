//! Links the tags of Voltrus PLC devices to the readings of their poller.
//!
//! Adding a tag to a Voltrus PLC device creates a data source for it. That
//! data source used to carry the device's name as `device_id`, while the
//! poller files its readings (and the historian stores them) under the
//! device's numeric id, so the tag never found them. [`link`] gives each such
//! data source its device's id, and records in its `source_config`:
//!
//! * `variable`: the PLC variable it reads, which also says what a write to
//!   the tag goes to;
//! * `tag`: the metric the poller files that variable under
//!   ([`crate::voltrus_plc::metric_names`]).
//!
//! It runs at every start, and whenever the devices' tags change. A data
//! source that is linked already is not written again.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::Connection;
use serde_json::Value;

use crate::models::VoltrusPlcTag;
use crate::voltrus_plc::{SOURCE_TYPE, metric_names};

/// The key of the data source made for `variable` of the device `name`.
pub(in crate::storage) fn source_key(name: &str, variable: &str) -> String {
    format!("voltrus_plc_{name}:{variable}")
}

struct Device {
    name: String,
    /// (variable, metric)
    tags: Vec<(String, String)>,
}

struct Source {
    id: i64,
    key: String,
    device_id: String,
    config: String,
}

/// Link every Voltrus PLC data source, and rewrite the screen bindings of
/// those whose device id changes. The caller holds the transaction.
pub(in crate::storage) fn link(conn: &Connection) -> Result<()> {
    let sources: Vec<Source> = conn
        .prepare(
            "SELECT id, key, device_id, source_config FROM data_sources
             WHERE source_type IN ('voltrus-plc', 'voltrus_plc') ORDER BY id",
        )?
        .query_map([], |r| {
            Ok(Source {
                id: r.get(0)?,
                key: r.get(1)?,
                device_id: r.get(2)?,
                config: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    if sources.is_empty() {
        return Ok(());
    }
    let devices = read_devices(conn)?;

    let mut moved = Vec::new();
    for s in &sources {
        let mut config = match serde_json::from_str::<Value>(&s.config) {
            Ok(Value::Object(m)) => m,
            Ok(_) => continue,
            Err(_) => serde_json::Map::new(),
        };
        let device_id = match device_named_by(s, &config, &devices) {
            Some(id) => {
                moved.push((s, id.to_string()));
                id
            }
            None => match s.device_id.parse::<i64>() {
                Ok(id) => id,
                Err(_) => continue,
            },
        };
        let Some(device) = devices.get(&device_id) else {
            continue;
        };
        let Some((variable, metric)) = tag_of(&s.key, &config, device_id, device) else {
            continue;
        };
        let text = |key: &str| config.get(key).and_then(Value::as_str);
        if text("variable") != Some(variable) || text("tag") != Some(metric) {
            config.insert("variable".into(), Value::from(variable));
            config.insert("tag".into(), Value::from(metric));
            conn.execute(
                "UPDATE data_sources SET source_config = ?1 WHERE id = ?2",
                rusqlite::params![Value::Object(config).to_string(), s.id],
            )?;
        }
    }
    if moved.is_empty() {
        return Ok(());
    }

    // Screens name a tag as `<device id>/<key>`: they follow the new id.
    let refs_before = crate::project_yaml::export::tag_refs(conn)?;
    for (s, id) in &moved {
        conn.execute(
            "UPDATE data_sources SET device_id = ?1 WHERE id = ?2",
            rusqlite::params![id, s.id],
        )?;
        tracing::info!(
            "Data source '{}': Voltrus PLC '{}' is now device id {id}",
            s.key,
            s.device_id
        );
    }
    crate::project_yaml::binding_refs::rewrite_after_rename(conn, &refs_before)?;
    Ok(())
}

fn read_devices(conn: &Connection) -> Result<HashMap<i64, Device>> {
    let mut tags: HashMap<i64, Vec<VoltrusPlcTag>> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT id, device_id, variable_name, display_name FROM voltrus_plc_tags ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(VoltrusPlcTag {
            id: r.get(0)?,
            device_id: r.get(1)?,
            variable_name: r.get(2)?,
            display_name: r.get(3)?,
            data_type: String::new(),
            created_at: 0,
        })
    })?;
    for tag in rows {
        let tag = tag?;
        tags.entry(tag.device_id).or_default().push(tag);
    }
    let mut stmt = conn.prepare("SELECT id, name FROM voltrus_plc_devices")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = HashMap::new();
    for row in rows {
        let (id, name) = row?;
        let tags = tags.remove(&id).unwrap_or_default();
        let metrics = metric_names(&tags);
        let tags = tags.into_iter().map(|t| t.variable_name).zip(metrics);
        out.insert(
            id,
            Device {
                name,
                tags: tags.collect(),
            },
        );
    }
    Ok(out)
}

/// The id of the device whose name `s` has as its `device_id`; `None` when
/// it has an id already, or when no device or several have the name.
fn device_named_by(
    s: &Source,
    config: &serde_json::Map<String, Value>,
    devices: &HashMap<i64, Device>,
) -> Option<i64> {
    let name = s.device_id.as_str();
    let numeric = name.parse::<i64>().is_ok();
    // A device can be called "2". Only a data source that was never linked
    // and has that name in its key means the name.
    if numeric && (config.contains_key("variable") || !s.key.starts_with(&source_key(name, ""))) {
        return None;
    }
    let mut ids = devices.iter().filter(|(_, d)| d.name == name);
    match (ids.next(), ids.next()) {
        (Some((id, _)), None) if numeric && id.to_string() == name => None,
        (Some((id, _)), None) => Some(*id),
        (None, _) if numeric => None,
        (first, _) => {
            tracing::warn!(
                "Data source '{}' names Voltrus PLC '{name}', {}; it stays without a value",
                s.key,
                match first {
                    None => "which does not exist",
                    Some(_) => "which several devices are called",
                }
            );
            None
        }
    }
}

/// The variable a data source reads and its metric: the recorded variable,
/// else the one its key ends with. A `tag` someone set by hand is left alone.
fn tag_of<'a>(
    key: &str,
    config: &serde_json::Map<String, Value>,
    device_id: i64,
    device: &'a Device,
) -> Option<(&'a str, &'a str)> {
    let pick = |(v, m): &'a (String, String)| (v.as_str(), m.as_str());
    if let Some(variable) = config.get("variable").and_then(Value::as_str) {
        return device.tags.iter().find(|(v, _)| v == variable).map(pick);
    }
    if config.get("tag").and_then(Value::as_str).is_some() {
        return None;
    }
    if let Some(tag) = device
        .tags
        .iter()
        .find(|(v, _)| key == source_key(&device.name, v))
    {
        return Some(pick(tag));
    }
    let mut fits = device.tags.iter().filter(|(v, _)| {
        key == v || key == format!("{device_id}.{v}") || key.ends_with(&format!(":{v}"))
    });
    match (fits.next(), fits.next()) {
        (Some(tag), None) => Some(pick(tag)),
        _ => None,
    }
}

/// [`link`] at start. A failure leaves the tags as they were and does not
/// stop the server.
pub(super) fn repair(conn: &Connection) {
    let run = || -> Result<()> {
        let tx = conn.unchecked_transaction()?;
        link(&tx)?;
        tx.commit()?;
        Ok(())
    };
    if let Err(e) = run() {
        tracing::warn!("Linking {SOURCE_TYPE} data sources to their devices failed: {e:#}");
    }
}
