//! `find`: tags by key, path, device, name, equipment type, instance, role or
//! quality; `instances`: equipment instances with their role tags.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};

use super::TagSnapshot;
use crate::models::DataSource;

/// What to look for. Every field given must match; an empty query matches
/// every tag. Patterns take `*` (any characters but `/`), `**` (anything,
/// across `/`) and `?` (one character).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TagQuery {
    /// Tag keys, exactly.
    #[serde(default)]
    pub keys: Option<Vec<String>>,
    /// Pattern on the key: `pump_*_run`.
    #[serde(default)]
    pub key: Option<String>,
    /// Pattern on the tag's path (the UNS tree): `site/line2/**`.
    #[serde(default)]
    pub path: Option<String>,
    /// The device the tag belongs to.
    #[serde(default)]
    pub device: Option<String>,
    /// Pattern on the tag's name.
    #[serde(default)]
    pub name: Option<String>,
    /// Equipment type id: tags of every instance of the type.
    #[serde(default, rename = "type")]
    pub type_id: Option<String>,
    /// Equipment instance name.
    #[serde(default)]
    pub instance: Option<String>,
    /// With `type` or `instance`: only these roles (`run`, `fault`, ...).
    #[serde(default)]
    pub role: Option<RoleSel>,
    /// Data quality of the current value: `good`, `bad` (any bad), `uncertain`
    /// (any uncertain) or an exact quality (`bad_comm_failure`).
    #[serde(default)]
    pub quality: Option<String>,
}

/// One role or several.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum RoleSel {
    One(String),
    Many(Vec<String>),
}

impl RoleSel {
    fn matches(&self, role: &str) -> bool {
        match self {
            RoleSel::One(r) => r == role,
            RoleSel::Many(rs) => rs.iter().any(|r| r == role),
        }
    }
}

/// Where a tag sits in the equipment model.
#[derive(Debug, Clone)]
struct Membership {
    instance: String,
    type_id: String,
    role: String,
}

/// Glob match: `**` any characters, `*` any but `/`, `?` one character.
pub fn glob(pattern: &str, text: &str) -> bool {
    fn go(p: &[u8], t: &[u8]) -> bool {
        match p.first() {
            None => t.is_empty(),
            Some(b'*') if p.get(1) == Some(&b'*') => {
                let rest = &p[2..];
                (0..=t.len()).any(|i| go(rest, &t[i..]))
            }
            Some(b'*') => {
                let rest = &p[1..];
                for i in 0..=t.len() {
                    if go(rest, &t[i..]) {
                        return true;
                    }
                    if i < t.len() && t[i] == b'/' {
                        break;
                    }
                }
                false
            }
            Some(b'?') => !t.is_empty() && go(&p[1..], &t[1..]),
            Some(c) => t.first() == Some(c) && go(&p[1..], &t[1..]),
        }
    }
    go(pattern.as_bytes(), text.as_bytes())
}

fn quality_matches(want: &str, have: &str) -> bool {
    match want {
        "bad" | "uncertain" => have.starts_with(want),
        _ => have == want,
    }
}

/// A tag as `find` returns it.
pub fn tag_info(ds: &DataSource) -> Value {
    json!({
        "key": ds.key,
        "name": ds.name,
        "unit": ds.unit,
        "decimals": ds.decimals,
        "min": serde_json::Number::from_f64(ds.min_val).map_or(Value::Null, Value::Number),
        "max": serde_json::Number::from_f64(ds.max_val).map_or(Value::Null, Value::Number),
        "path": ds.path,
        "device": ds.device_id,
    })
}

/// Every resolved role tag of every instance: key → membership.
async fn memberships(
    storage: &crate::storage::Storage,
) -> anyhow::Result<HashMap<String, Membership>> {
    let (types, insts, world) = storage.equipment_state().await?;
    let mut out = HashMap::new();
    for inst in &insts {
        let Some(t) = types.iter().find(|t| t.id == inst.type_id) else {
            continue;
        };
        let res = crate::equipment_types::resolve::resolve(t, inst, &world);
        for r in res.roles.iter().filter(|r| r.owns_tag()) {
            out.entry(r.key.clone()).or_insert_with(|| Membership {
                instance: inst.name.clone(),
                type_id: inst.type_id.clone(),
                role: r.role.clone(),
            });
        }
    }
    Ok(out)
}

/// The tags matching `q`, in configuration order. `snapshot` answers the
/// quality filter.
pub async fn find(
    storage: &crate::storage::Storage,
    snapshot: Option<&TagSnapshot>,
    q: &TagQuery,
) -> anyhow::Result<Vec<Value>> {
    let sources = storage.list_data_sources(None).await?;
    let wants_model = q.type_id.is_some() || q.instance.is_some() || q.role.is_some();
    let model = if wants_model {
        memberships(storage).await?
    } else {
        HashMap::new()
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for ds in &sources {
        if !seen.insert(ds.key.as_str()) {
            continue;
        }
        if q.keys
            .as_ref()
            .is_some_and(|ks| !ks.contains(&ds.key))
            || q.key.as_ref().is_some_and(|p| !glob(p, &ds.key))
            || q.path
                .as_ref()
                .is_some_and(|p| !glob(p, ds.path.as_deref().unwrap_or("")))
            || q.device.as_ref().is_some_and(|d| *d != ds.device_id)
            || q.name.as_ref().is_some_and(|p| !glob(p, &ds.name))
        {
            continue;
        }
        let member = model.get(&ds.key);
        if wants_model {
            let Some(m) = member else { continue };
            if q.type_id.as_ref().is_some_and(|t| *t != m.type_id)
                || q.instance.as_ref().is_some_and(|i| *i != m.instance)
                || q.role.as_ref().is_some_and(|r| !r.matches(&m.role))
            {
                continue;
            }
        }
        if let Some(want) = &q.quality {
            let have = snapshot
                .and_then(|s| s.get(&ds.key))
                .map(|t| t.quality.as_str())
                .unwrap_or("bad_config_error");
            if !quality_matches(want, have) {
                continue;
            }
        }
        let mut info = tag_info(ds);
        if let Some(m) = member {
            info["instance"] = json!(m.instance);
            info["type"] = json!(m.type_id);
            info["role"] = json!(m.role);
        }
        out.push(info);
    }
    Ok(out)
}

/// Equipment instances (of `type_id`, or all) with their role tags:
/// `[{name, type, device, tags: {role: key}}]`.
pub async fn instances(
    storage: &crate::storage::Storage,
    type_id: Option<&str>,
) -> anyhow::Result<Vec<Value>> {
    let (types, insts, world) = storage.equipment_state().await?;
    let mut out = Vec::new();
    for inst in insts
        .iter()
        .filter(|i| type_id.is_none_or(|t| i.type_id == t))
    {
        let Some(t) = types.iter().find(|t| t.id == inst.type_id) else {
            continue;
        };
        let res = crate::equipment_types::resolve::resolve(t, inst, &world);
        let tags: serde_json::Map<String, Value> = res
            .roles
            .iter()
            .filter(|r| r.resolved())
            .map(|r| (r.role.clone(), json!(r.key)))
            .collect();
        out.push(
            json!({"name": inst.name, "type": inst.type_id, "device": inst.device, "tags": tags}),
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("site/line2/**", "site/line2/p1/run"));
        assert!(glob("site/*/run", "site/p1/run"));
        assert!(!glob("site/*/run", "site/a/b/run"));
        assert!(glob("pump_?_run", "pump_1_run"));
        assert!(glob("*", "anything"));
        assert!(!glob("p*", "x/p1"));
        assert!(glob("**", ""));
    }

    #[test]
    fn query_parses_and_refuses_unknown_fields() {
        let q: TagQuery =
            serde_json::from_value(json!({"type": "pump", "role": ["run", "fault"]})).unwrap();
        assert_eq!(q.type_id.as_deref(), Some("pump"));
        assert!(q.role.unwrap().matches("fault"));
        assert!(serde_json::from_value::<TagQuery>(json!({"typ": "pump"})).is_err());
    }

    #[test]
    fn quality_families() {
        assert!(quality_matches("bad", "bad_comm_failure"));
        assert!(quality_matches("good", "good"));
        assert!(!quality_matches("good", "uncertain_stale"));
    }
}
