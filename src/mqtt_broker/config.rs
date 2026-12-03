use std::collections::HashMap;
use std::net::SocketAddr;

use crate::models::MqttBrokerConfig;

/// Build a rumqttd Config from our MqttBrokerConfig.
pub fn build_rumqttd_config(config: &MqttBrokerConfig) -> rumqttd::Config {
    let name = format!("voltrus-mqtt-{}", config.port);
    let listen: SocketAddr = format!("0.0.0.0:{}", config.port)
        .parse()
        .expect("valid socket address");

    let server = rumqttd::ServerSettings {
        name,
        listen,
        tls: None,
        next_connection_delay_ms: 1,
        connections: rumqttd::ConnectionSettings {
            connection_timeout_ms: 60_000u16,
            max_payload_size: 268_435_456,
            max_inflight_count: 1000,
            auth: static_auth(&config.auth),
            external_auth: None,
            dynamic_filters: true,
        },
    };

    let mut v4 = HashMap::new();
    v4.insert("v4-1".to_string(), server);

    rumqttd::Config {
        id: 0,
        router: rumqttd::RouterConfig {
            max_connections: config.max_connections as usize,
            max_outgoing_packet_count: 1000,
            max_segment_size: 104857600,
            max_segment_count: 10,
            custom_segment: None,
            initialized_filters: None,
            shared_subscriptions_strategy: rumqttd::Strategy::RoundRobin,
        },
        v4: Some(v4),
        v5: None,
        ws: None,
        cluster: None,
        console: None,
        bridge: None,
        prometheus: None,
        metrics: None,
    }
}

/// Username/password pairs for rumqttd to check on CONNECT, with the same rule
/// as `auth::validate_credentials`: `mode: none`, or no users listed, leaves
/// the broker open. Voltrus's own subscriber is an in-process link and is
/// never asked for credentials.
fn static_auth(auth: &crate::models::MqttAuthConfig) -> Option<HashMap<String, String>> {
    if auth.mode == "none" {
        return None;
    }
    if auth.users.is_empty() {
        tracing::warn!(
            "mqtt_broker.auth.mode is '{}' but no users are listed: the broker accepts any client",
            auth.mode
        );
        return None;
    }
    Some(
        auth.users
            .iter()
            .map(|u| (u.username.clone(), u.password.clone()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_config_default() {
        let config = MqttBrokerConfig {
            enabled: true,
            port: 1883,
            max_connections: 500,
            auth: crate::models::MqttAuthConfig {
                mode: "none".to_string(),
                users: vec![],
            },
            max_tracked_topics: 10_000,
        };
        let _rumqttd = build_rumqttd_config(&config);
    }

    fn broker(mode: &str, users: Vec<crate::models::MqttUser>) -> MqttBrokerConfig {
        MqttBrokerConfig {
            enabled: true,
            port: 1883,
            max_connections: 500,
            auth: crate::models::MqttAuthConfig {
                mode: mode.to_string(),
                users,
            },
            max_tracked_topics: 10_000,
        }
    }

    fn auth_of(c: &rumqttd::Config) -> Option<HashMap<String, String>> {
        c.v4.as_ref().unwrap()["v4-1"].connections.auth.clone()
    }

    #[test]
    fn configured_users_are_enforced() {
        let users = vec![crate::models::MqttUser {
            username: "plc".to_string(),
            password: "s3cret".to_string(),
        }];
        let auth = auth_of(&build_rumqttd_config(&broker("config", users))).expect("auth set");
        assert_eq!(auth.get("plc").map(String::as_str), Some("s3cret"));
        assert_eq!(auth.len(), 1);
    }

    #[test]
    fn mode_none_or_no_users_leaves_the_broker_open() {
        let users = vec![crate::models::MqttUser {
            username: "plc".to_string(),
            password: "s3cret".to_string(),
        }];
        assert!(auth_of(&build_rumqttd_config(&broker("none", users))).is_none());
        assert!(auth_of(&build_rumqttd_config(&broker("config", vec![]))).is_none());
    }
}
