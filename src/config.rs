use crate::models::AppConfig;
use anyhow::{Context, Result};
use std::fs;

pub fn load_config(path: &str) -> Result<AppConfig> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => {
            tracing::info!("Config file {path} not found, using defaults");
            return Ok(serde_yaml_neo::from_str("").unwrap());
        }
    };

    let mut config: AppConfig = serde_yaml_neo::from_str(&content)
        .with_context(|| format!("Failed to parse config file: {path}"))?;

    normalize(&mut config);
    validate(&config)?;

    Ok(config)
}

/// Trims `shared_accounts` and `login_hint`; a blank hint is no hint.
fn normalize(config: &mut AppConfig) {
    for name in &mut config.shared_accounts {
        *name = name.trim().to_string();
    }
    config.login_hint = config
        .login_hint
        .take()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    config.mcp.instructions = config
        .mcp
        .instructions
        .take()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
}

fn validate(config: &AppConfig) -> Result<()> {
    for name in &config.shared_accounts {
        anyhow::ensure!(!name.is_empty(), "shared_accounts has an empty username");
    }
    if let Some(hint) = &config.login_hint {
        let max = crate::models::LOGIN_HINT_MAX_CHARS;
        anyhow::ensure!(
            hint.chars().count() <= max,
            "login_hint is {} characters; it must be at most {max}",
            hint.chars().count()
        );
        anyhow::ensure!(
            !hint.chars().any(char::is_control),
            "login_hint must be a single line of plain text"
        );
    }

    if let Some(notes) = &config.mcp.instructions {
        let max = crate::models::MCP_INSTRUCTIONS_MAX_CHARS;
        anyhow::ensure!(
            notes.chars().count() <= max,
            "mcp.instructions is {} characters; it must be at most {max}",
            notes.chars().count()
        );
    }
    let public = &config.mcp.public;
    if public.enabled {
        anyhow::ensure!(
            public.calls_per_minute > 0,
            "mcp.public.calls_per_minute must be at least 1"
        );
        anyhow::ensure!(
            public.max_concurrent > 0,
            "mcp.public.max_concurrent must be at least 1"
        );
        anyhow::ensure!(
            public.max_response_bytes >= 4096,
            "mcp.public.max_response_bytes must be at least 4096"
        );
        anyhow::ensure!(
            public.max_history_hours > 0 && public.max_history_keys > 0 && public.max_list_rows > 0,
            "mcp.public.max_history_hours, max_history_keys and max_list_rows must be at least 1"
        );
    }

    let history = &config.history;
    anyhow::ensure!(
        history.max_points >= crate::models::MIN_POINTS_PER_TAG && history.max_concurrent > 0,
        "history.max_points must be at least {} and history.max_concurrent at least 1",
        crate::models::MIN_POINTS_PER_TAG
    );
    for (role, limits) in &history.roles {
        anyhow::ensure!(
            limits.max_tags != Some(0)
                && limits.max_window_hours != Some(0)
                && limits.max_concurrent != Some(0)
                && limits
                    .max_points
                    .is_none_or(|p| p >= crate::models::MIN_POINTS_PER_TAG),
            "history.roles.{role}: max_tags, max_window_hours and max_concurrent must be at \
             least 1, max_points at least {}",
            crate::models::MIN_POINTS_PER_TAG
        );
    }

    if let Some(ref smtp) = config.smtp {
        anyhow::ensure!(
            !smtp.host.is_empty(),
            "SMTP host is required when smtp is configured"
        );
    }

    if config.devices.is_empty() {
        return Ok(());
    }

    let mut ids = std::collections::HashSet::new();
    for device in &config.devices {
        anyhow::ensure!(!device.id.is_empty(), "Device ID cannot be empty");
        anyhow::ensure!(
            ids.insert(device.id.clone()),
            "Duplicate device ID: {}",
            device.id
        );
        anyhow::ensure!(
            (1..=crate::device_templates::MAX_INTERVAL_MS).contains(&device.interval_ms),
            "Device {} has interval_ms {}; it must be 1-{} (a 0 ms poll would spin the CPU)",
            device.id,
            device.interval_ms,
            crate::device_templates::MAX_INTERVAL_MS
        );
        anyhow::ensure!(
            !device.registers.is_empty(),
            "Device {} has no registers",
            device.id
        );

        let mut reg_names = std::collections::HashSet::new();
        for reg in &device.registers {
            anyhow::ensure!(
                reg_names.insert(reg.name.clone()),
                "Duplicate register name '{}' in device {}",
                reg.name,
                device.id
            );
        }
    }

    // Validate HA config
    if config.ha.enabled {
        anyhow::ensure!(!config.ha.node_id.is_empty(), "HA node_id cannot be empty");
        anyhow::ensure!(
            !config.ha.peer_address.is_empty(),
            "HA peer_address is required when HA is enabled"
        );
        anyhow::ensure!(
            ["primary", "standby", "auto"].contains(&config.ha.role.as_str()),
            "HA role must be 'primary', 'standby', or 'auto'"
        );
    }

    // Validate networks (unique IDs)
    let mut net_ids = std::collections::HashSet::new();
    for net in &config.networks {
        anyhow::ensure!(!net.id.is_empty(), "Network ID cannot be empty");
        anyhow::ensure!(
            net_ids.insert(net.id.clone()),
            "Duplicate network ID: {}",
            net.id
        );
    }

    // Validate device network references
    for device in &config.devices {
        if let Some(ref net_id) = device.network {
            anyhow::ensure!(
                net_ids.contains(net_id),
                "Device '{}' references unknown network '{}'",
                device.id,
                net_id
            );
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_load_valid_config() {
        let yaml = r#"
server_port: 8080
db_path: "test.db"
persist_interval_secs: 10
devices:
  - id: "dev1"
    ip: "192.168.1.10"
    registers:
      - name: "voltage"
        address: 40001
        type: "float32"
        scale: 0.1
"#;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        let config = load_config(f.path().to_str().unwrap()).unwrap();

        assert_eq!(config.server_port, 8080);
        assert_eq!(config.devices.len(), 1);
        assert_eq!(config.devices[0].id, "dev1");
        assert_eq!(config.devices[0].ip, "192.168.1.10");
        assert_eq!(config.devices[0].port, 502); // default
        assert_eq!(config.devices[0].registers.len(), 1);
        assert_eq!(config.devices[0].registers[0].scale, 0.1);
    }

    fn load_with_interval(interval: &str) -> Result<AppConfig> {
        let yaml = format!(
            r#"
devices:
  - id: "dev1"
    ip: "10.0.0.1"
    interval_ms: {interval}
    registers:
      - name: "temp"
        address: 100
"#
        );
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        load_config(f.path().to_str().unwrap())
    }

    #[test]
    fn test_interval_bounds() {
        for ok in ["1", "1000", "3600000"] {
            assert!(load_with_interval(ok).is_ok(), "{ok} should be accepted");
        }
        for bad in ["0", "3600001"] {
            let err = load_with_interval(bad).unwrap_err().to_string();
            assert!(
                err.contains("dev1") && err.contains("1-3600000"),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn test_defaults_applied() {
        let yaml = r#"
devices:
  - id: "dev1"
    ip: "10.0.0.1"
    registers:
      - name: "temp"
        address: 100
"#;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        let config = load_config(f.path().to_str().unwrap()).unwrap();

        assert_eq!(config.server_port, 3000);
        assert_eq!(config.db_path, "data.db");
        assert_eq!(config.persist_interval_secs, 5);
        assert_eq!(config.devices[0].port, 502);
        assert_eq!(config.devices[0].unit_id, 1);
        assert_eq!(config.devices[0].interval_ms, 1000);
        assert_eq!(config.devices[0].registers[0].scale, 1.0); // default
    }

    #[test]
    fn test_no_devices_ok() {
        let yaml = "devices: []\n";
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        let config = load_config(f.path().to_str().unwrap()).unwrap();
        assert!(config.devices.is_empty());
    }

    #[test]
    fn test_duplicate_device_id_fails() {
        let yaml = r#"
devices:
  - id: "dev1"
    ip: "10.0.0.1"
    registers:
      - name: "temp"
        address: 100
  - id: "dev1"
    ip: "10.0.0.2"
    registers:
      - name: "temp"
        address: 100
"#;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        let result = load_config(f.path().to_str().unwrap());
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Duplicate device ID")
        );
    }

    #[test]
    fn test_duplicate_register_name_fails() {
        let yaml = r#"
devices:
  - id: "dev1"
    ip: "10.0.0.1"
    registers:
      - name: "temp"
        address: 100
      - name: "temp"
        address: 102
"#;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        let result = load_config(f.path().to_str().unwrap());
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Duplicate register name")
        );
    }

    #[test]
    fn test_file_not_found_returns_default() {
        let config = load_config("/nonexistent/config.yaml").unwrap();
        assert!(config.devices.is_empty());
    }

    #[test]
    fn test_smtp_missing_host_fails() {
        let yaml = r#"
smtp:
  host: ""
  username: "user"
  password: "pass"
"#;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        let result = load_config(f.path().to_str().unwrap());
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("SMTP host is required")
        );
    }

    #[test]
    fn test_smtp_defaults_applied() {
        let yaml = r#"
smtp:
  host: "smtp.example.com"
  username: "user"
  password: "pass"
"#;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        let config = load_config(f.path().to_str().unwrap()).unwrap();
        let smtp = config.smtp.unwrap();
        assert_eq!(smtp.host, "smtp.example.com");
        assert_eq!(smtp.port, 587);
        assert_eq!(smtp.encryption, crate::models::SmtpEncryption::StartTls);
        assert_eq!(smtp.from_address, "voltrus@example.com");
        assert_eq!(smtp.from_name, "Voltrus");
    }

    #[test]
    fn test_smtp_optional() {
        let yaml = "devices: []\n";
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        let config = load_config(f.path().to_str().unwrap()).unwrap();
        assert!(config.smtp.is_none());
    }
}
