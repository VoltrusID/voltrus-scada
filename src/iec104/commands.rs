//! Tag writes for IEC 104: a tag's `source_config` names the command object; the command runs on
//! the station's connection (stations often accept one controlling station), select then execute
//! by default, with the node role checked before each step.

use std::sync::LazyLock;

use anyhow::Result;
use dashmap::DashMap;
use mt_iec104::{CommandKind, CommandMode, CommandRequest, Master};

use crate::models::WriteResult;

static SESSIONS: LazyLock<DashMap<String, Master>> = LazyLock::new(DashMap::new);

/// Keeps a connection's master registered while it lives.
pub struct Registration {
    key: String,
}

impl Drop for Registration {
    fn drop(&mut self) {
        SESSIONS.remove(&self.key);
    }
}

pub fn register(cache_id: &str, master: Master) -> Registration {
    SESSIONS.insert(cache_id.to_string(), master);
    Registration {
        key: cache_id.to_string(),
    }
}

/// Command timeouts that fit the command queue's 30 s limit for a whole write.
const ACTCON_MS: u64 = 8_000;
const ACTTERM_MS: u64 = 10_000;

/// The command for writing `value` to the tag described by `source_config`:
///
/// ```json
/// { "ca": 1, "ioa": 2001, "type": "double", "mode": "sbo" }
/// { "ca": 1, "ioa": 2301, "type": "setpoint_float", "mode": "direct", "time_tag": true }
/// ```
///
/// `type` is `single` (value 0/1), `double` (value 2 = ON/close, 1 = OFF/open: the double point
/// states, so the read-back compares with the position point), `step` (2 = higher, 1 = lower),
/// `setpoint_normalized` (-1 to 1), `setpoint_scaled`, `setpoint_float` or `bitstring`. `mode` is
/// `sbo` (default for single, double and step) or `direct` (default for set points). `qu` 0-3,
/// `time_tag` for the CP56Time2a types, `actterm_ms` (0 = do not wait for the termination).
pub fn parse_write_target(source_config: &str, value: f64) -> Result<CommandRequest> {
    let cfg: serde_json::Value = serde_json::from_str(source_config)
        .map_err(|e| anyhow::anyhow!("IEC 104 source_config is not JSON: {e}"))?;
    let num = |k: &str| cfg.get(k).and_then(|v| v.as_u64());
    let ca = num("ca")
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| anyhow::anyhow!("IEC 104 source_config needs ca (0-65535)"))?;
    let ioa = num("ioa")
        .filter(|v| *v <= 0xFF_FFFF)
        .ok_or_else(|| anyhow::anyhow!("IEC 104 source_config needs ioa (0-16777215)"))?
        as u32;
    let kind = cfg.get("type").and_then(|v| v.as_str()).unwrap_or("double");
    let whole = |what: &str, allowed: &[f64]| -> Result<f64> {
        if allowed.contains(&value) {
            Ok(value)
        } else {
            anyhow::bail!("{what} takes {allowed:?}, not {value}")
        }
    };
    let command = match kind {
        "single" => CommandKind::Single {
            on: whole("a single command", &[0.0, 1.0])? == 1.0,
        },
        "double" => CommandKind::Double {
            on: whole("a double command (2 = ON/close, 1 = OFF/open)", &[1.0, 2.0])? == 2.0,
        },
        "step" => CommandKind::Step {
            higher: whole("a step command (2 = higher, 1 = lower)", &[1.0, 2.0])? == 2.0,
        },
        "setpoint_normalized" if (-1.0..=1.0).contains(&value) => CommandKind::SetpointNormalized {
            value: mt_iec104::elements::f64_to_normalized(value),
        },
        "setpoint_normalized" => anyhow::bail!("a normalised set point takes -1 to 1, not {value}"),
        "setpoint_scaled"
            if value.fract() == 0.0
                && (f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&value) =>
        {
            CommandKind::SetpointScaled {
                value: value as i16,
            }
        }
        "setpoint_scaled" => {
            anyhow::bail!("a scaled set point takes a whole number -32768 to 32767, not {value}")
        }
        "setpoint_float" if value.is_finite() && value.abs() <= f64::from(f32::MAX) => {
            CommandKind::SetpointFloat {
                value: value as f32,
            }
        }
        "setpoint_float" => anyhow::bail!("{value} does not fit a short float"),
        "bitstring" if value.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&value) => {
            CommandKind::Bitstring {
                value: value as u32,
            }
        }
        "bitstring" => {
            anyhow::bail!("a bitstring takes a whole number 0 to 4294967295, not {value}")
        }
        other => anyhow::bail!(
            "IEC 104 command type '{other}' is not single, double, step, setpoint_normalized, setpoint_scaled, setpoint_float or bitstring"
        ),
    };
    let default_sbo = matches!(
        command,
        CommandKind::Single { .. } | CommandKind::Double { .. } | CommandKind::Step { .. }
    );
    let mode = match cfg.get("mode").and_then(|v| v.as_str()) {
        None if default_sbo => CommandMode::SelectExecute,
        None => CommandMode::Direct,
        Some("sbo" | "select") => CommandMode::SelectExecute,
        Some("direct") => CommandMode::Direct,
        Some(m) => anyhow::bail!("IEC 104 mode '{m}' is not sbo or direct"),
    };
    let qu = num("qu").unwrap_or(0);
    if qu > 31 {
        anyhow::bail!("qu {qu} does not fit five bits");
    }
    Ok(CommandRequest {
        ca,
        ioa,
        command,
        mode,
        time_tag: cfg
            .get("time_tag")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        qu: qu as u8,
        actcon_timeout_ms: ACTCON_MS,
        actterm_timeout_ms: num("actterm_ms").unwrap_or(ACTTERM_MS).min(ACTTERM_MS),
    })
}

/// Run a tag write on the station's connection.
pub async fn execute(cache_id: &str, source_config: &str, value: f64) -> WriteResult {
    let failed = |error: String| WriteResult {
        success: false,
        device_response: None,
        error: Some(error),
        latency_ms: 0,
    };
    if !crate::node_role::is_active() {
        return WriteResult::refused_passive();
    }
    let request = match parse_write_target(source_config, value) {
        Ok(r) => r,
        Err(e) => return failed(e.to_string()),
    };
    let Some(master) = SESSIONS.get(cache_id).map(|m| m.clone()) else {
        return failed(format!("IEC 104 station {cache_id} is not connected"));
    };
    let started = std::time::Instant::now();
    let outcome = master
        .command_guarded(&request, &crate::node_role::is_active)
        .await;
    let steps: Vec<String> = outcome
        .steps
        .iter()
        .map(|s| {
            format!(
                "{:?} {}{}",
                s.phase,
                s.cause,
                if s.negative { " (negative)" } else { "" }
            )
            .to_lowercase()
        })
        .collect();
    let latency_ms = started.elapsed().as_millis() as u64;
    if outcome.ok {
        WriteResult {
            success: true,
            device_response: Some(steps.join(", ")),
            error: None,
            latency_ms,
        }
    } else {
        WriteResult {
            success: false,
            device_response: (!steps.is_empty()).then(|| steps.join(", ")),
            error: Some(format!(
                "IEC 104 command failed: {}",
                outcome.error.unwrap_or_default()
            )),
            latency_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_configs_become_commands() {
        let r = parse_write_target(r#"{"ca":1,"ioa":2001,"type":"double"}"#, 2.0).unwrap();
        assert_eq!(
            (r.ca, r.ioa, r.command, r.mode),
            (
                1,
                2001,
                CommandKind::Double { on: true },
                CommandMode::SelectExecute
            )
        );
        assert_eq!(r.type_id(), mt_iec104::TypeId::C_DC_NA_1);
        let r = parse_write_target(
            r#"{"ca":1,"ioa":2301,"type":"setpoint_float","time_tag":true}"#,
            4.5,
        )
        .unwrap();
        assert_eq!(
            (r.command, r.mode),
            (
                CommandKind::SetpointFloat { value: 4.5 },
                CommandMode::Direct
            )
        );
        assert_eq!(r.type_id(), mt_iec104::TypeId::C_SE_TC_1);
        let r = parse_write_target(
            r#"{"ca":2,"ioa":7,"type":"single","mode":"direct","qu":1}"#,
            0.0,
        )
        .unwrap();
        assert_eq!(
            (r.command, r.mode, r.qu),
            (CommandKind::Single { on: false }, CommandMode::Direct, 1)
        );
        assert!(
            r.actcon_timeout_ms + r.actcon_timeout_ms + r.actterm_timeout_ms <= 30_000,
            "fits the queue's write timeout"
        );
    }

    #[test]
    fn wrong_values_and_configs_are_refused() {
        assert!(
            parse_write_target(r#"{"ca":1,"ioa":1,"type":"double"}"#, 0.0).is_err(),
            "0 is not a double command state"
        );
        assert!(parse_write_target(r#"{"ca":1,"ioa":1,"type":"step"}"#, 3.0).is_err());
        assert!(
            parse_write_target(r#"{"ca":1,"ioa":1,"type":"setpoint_normalized"}"#, 1.5).is_err()
        );
        assert!(parse_write_target(r#"{"ca":1,"ioa":1,"type":"setpoint_scaled"}"#, 1.5).is_err());
        assert!(parse_write_target(r#"{"ioa":1}"#, 1.0).is_err());
        assert!(parse_write_target(r#"{"ca":1,"ioa":16777216}"#, 1.0).is_err());
        assert!(parse_write_target(r#"{"ca":1,"ioa":1,"type":"valve"}"#, 1.0).is_err());
        assert!(parse_write_target(r#"{"ca":1,"ioa":1,"mode":"later"}"#, 1.0).is_err());
    }
}
