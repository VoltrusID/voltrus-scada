//! Tags of a Voltrus PLC device, read from a small stand-in for the PLC
//! runtime's HTTP API.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use http::StatusCode;
use serde_json::{Value, json};

use crate::api::tests::*;
use crate::storage::Storage;

type Vars = Arc<Mutex<HashMap<String, f64>>>;

async fn runtime(vars: &[(&str, f64)]) -> (String, Vars) {
    let vars: Vars = Arc::new(Mutex::new(
        vars.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
    ));
    let app = Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .route(
            "/api/variables",
            get(|State(v): State<Vars>| async move { Json(v.lock().unwrap().clone()) }),
        )
        .route(
            "/api/variables/{name}",
            post(
                |State(v): State<Vars>, Path(name): Path<String>, Json(body): Json<Value>| async move {
                    let value = body["value"].as_f64().unwrap();
                    v.lock().unwrap().insert(name, value);
                    "ok"
                },
            ),
        )
        .with_state(vars.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, vars)
}

struct Site {
    app: Router,
    state: AppState,
    cookie: String,
}

async fn site() -> Site {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    Site { app, state, cookie }
}

impl Site {
    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        send_request(&self.app, method, uri, None, Some(&self.cookie), body).await
    }

    async fn device(&self, name: &str, url: &str) -> i64 {
        let body = json!({"name": name, "url": url, "transport": "websocket", "interval_ms": 100});
        let (status, made) = self
            .send("POST", "/api/v1/voltrus-plc/devices", Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        made["id"].as_i64().unwrap()
    }

    async fn tag(&self, device: i64, variable: &str, display: &str) -> i64 {
        let (status, made) = self
            .send(
                "POST",
                &format!("/api/v1/voltrus-plc/devices/{device}/tags"),
                Some(json!({"variable_name": variable, "display_name": display})),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        made["id"].as_i64().unwrap()
    }

    async fn start(&self, device: i64) {
        let uri = format!("/api/v1/voltrus-plc/devices/{device}/start");
        let (status, body) = self.send("POST", &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn row(&self, key: &str) -> Value {
        let (status, rows) = self.send("GET", "/api/v1/data", None).await;
        assert_eq!(status, StatusCode::OK, "{rows}");
        rows.as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == key)
            .unwrap_or_else(|| panic!("no tag {key} in {rows}"))
            .clone()
    }

    /// Wait until the live screens show `value` for the tag `key`.
    async fn shows(&self, key: &str, value: f64) {
        let mut row = Value::Null;
        for _ in 0..100 {
            row = self.row(key).await;
            if row["value"].as_f64() == Some(value) && row["status"] == "normal" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{key} never showed {value}: {row}");
    }

    async fn keys(&self) -> Vec<String> {
        let sources = self.state.storage.list_data_sources(None).await.unwrap();
        sources.into_iter().map(|s| s.key).collect()
    }
}

#[tokio::test]
async fn a_tag_shows_the_plcs_value() {
    let (url, _) = runtime(&[("speed", 12.5), ("level", 40.0)]).await;
    let site = site().await;
    let plc = site.device("Mixer", &url).await;
    site.tag(plc, "speed", "Motor speed").await;

    let sources = site.state.storage.list_data_sources(None).await.unwrap();
    assert!(
        crate::alarm_eval::is_device_source_type(&sources[0].source_type),
        "its limits raise alarms"
    );
    let before = site.row("voltrus_plc_Mixer:speed").await;
    assert_eq!(before["status"], "offline", "never read: {before}");

    site.start(plc).await;
    site.shows("voltrus_plc_Mixer:speed", 12.5).await;

    // A tag added while the device is polled is read too.
    site.tag(plc, "level", "").await;
    site.shows("voltrus_plc_Mixer:level", 40.0).await;
    site.state.poller_manager.stop(&plc.to_string()).await;
}

#[tokio::test]
async fn tags_with_the_same_display_name_keep_their_own_values() {
    let (url, _) = runtime(&[("a", 1.0), ("b", 2.0), ("c", 3.0)]).await;
    let site = site().await;
    let plc = site.device("Mixer", &url).await;
    // `Temp` twice, and a display name that is another tag's variable.
    site.tag(plc, "a", "Temp").await;
    site.tag(plc, "b", "Temp").await;
    site.tag(plc, "c", "a").await;
    site.start(plc).await;
    site.shows("voltrus_plc_Mixer:a", 1.0).await;
    site.shows("voltrus_plc_Mixer:b", 2.0).await;
    site.shows("voltrus_plc_Mixer:c", 3.0).await;
    site.state.poller_manager.stop(&plc.to_string()).await;
}

#[tokio::test]
async fn stored_history_is_found_under_the_device_id() {
    let site = site().await;
    let plc = site.device("Mixer", "127.0.0.1:1").await;
    site.tag(plc, "speed", "Motor speed").await;
    let ts = crate::timeutil::now_secs() - 300;
    site.state
        .storage
        .insert_batch(&[(plc.to_string(), ts, "Motor speed".into(), 12.5)])
        .await
        .unwrap();
    let uri = "/api/v1/history?range=1h&sensor=voltrus_plc_Mixer:speed";
    let (status, body) = site.send("GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body.to_string();
    assert!(text.contains("12.5"), "{text}");
}

#[tokio::test]
async fn a_write_reaches_the_variable_of_a_tag_made_on_the_device() {
    // A `:` in the device's name must not hide the variable.
    let (url, vars) = runtime(&[("speed", 12.5)]).await;
    let site = site().await;
    let plc = site.device("Hall:Mixer", &url).await;
    site.tag(plc, "speed", "Motor speed").await;
    let sources = site.state.storage.list_data_sources(None).await.unwrap();
    let policy = crate::models::WritePolicyUpdate {
        writable: Some(true),
        write_min: None,
        write_max: None,
        write_max_rate: None,
        write_requires_reason: None,
        write_deadband: None,
    };
    site.state
        .storage
        .update_write_policy(sources[0].id, &policy)
        .await
        .unwrap();
    let uri = format!("/api/v1/voltrus-plc/devices/{plc}/write");
    let body = json!({"variable": "speed", "value": 30.0});
    let (status, body) = site.send("POST", &uri, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(vars.lock().unwrap()["speed"], 30.0);
}

#[tokio::test]
async fn a_refusal_with_status_200_is_a_failed_write() {
    let app = Router::new().route(
        "/api/variables/{name}",
        post(|| async { Json(json!({"success": false, "error": "Variable not found"})) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let result = crate::voltrus_plc::write_tag(&url, "websocket", "gone", 1.0).await;
    assert!(!result.success);
    assert!(result.error.unwrap().contains("Variable not found"));
}

/// The write path of the screens: a queued command.
#[tokio::test]
async fn a_queued_write_reaches_the_plc() {
    let (url, vars) = runtime(&[("speed", 12.5)]).await;
    let site = site().await;
    let plc = site.device("Mixer", &url).await;
    site.tag(plc, "speed", "Motor speed").await;
    let sources = site.state.storage.list_data_sources(None).await.unwrap();
    let mut command: crate::models::Command = serde_json::from_value(json!({
        "id": "cmd-1", "data_source_id": sources[0].id, "device_id": plc,
        "protocol": sources[0].source_type, "value": "10.7", "status": "pending",
        "policy": "immediate", "scheduled_at": null, "retry_count": 0, "max_retries": 0,
        "error_message": null, "created_at": 0, "sent_at": null, "acked_at": null,
        "resolved_at": null, "created_by": "admin",
    }))
    .unwrap();
    #[cfg(feature = "modbus")]
    let queue = crate::command_queue::CommandQueue::new(
        site.state.storage.clone(),
        site.state.cache.clone(),
        site.state.modbus_pool.clone(),
    );
    #[cfg(not(feature = "modbus"))]
    let queue = crate::command_queue::CommandQueue::new(
        site.state.storage.clone(),
        site.state.cache.clone(),
    );
    let result = queue.execute_write(&command).await;
    assert!(result.success, "{:?}", result.error);
    assert_eq!(vars.lock().unwrap()["speed"], 10.7);

    command.device_id = plc + 1;
    assert!(!queue.execute_write(&command).await.success);
}

#[tokio::test]
async fn deleting_a_tag_or_its_device_deletes_the_data_sources() {
    let site = site().await;
    let plc = site.device("Mixer", "127.0.0.1:1").await;
    let other = site.device("Filler", "127.0.0.1:1").await;
    let speed = site.tag(plc, "speed", "").await;
    site.tag(plc, "level", "").await;
    site.tag(other, "speed", "").await;

    let uri = format!("/api/v1/voltrus-plc/devices/{plc}/tags/{speed}");
    let (status, body) = site.send("DELETE", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        site.keys().await,
        ["voltrus_plc_Mixer:level", "voltrus_plc_Filler:speed"]
    );

    let uri = format!("/api/v1/voltrus-plc/devices/{plc}");
    let (status, body) = site.send("DELETE", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(site.keys().await, ["voltrus_plc_Filler:speed"]);
}

#[tokio::test]
async fn two_devices_cannot_have_the_same_name() {
    let site = site().await;
    let plc = site.device("Mixer", "127.0.0.1:1").await;
    site.device("Filler", "127.0.0.1:1").await;
    let body = json!({"name": "Mixer", "url": "127.0.0.1:2"});
    let (status, _) = site
        .send("POST", "/api/v1/voltrus-plc/devices", Some(body))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let uri = format!("/api/v1/voltrus-plc/devices/{plc}");
    let (status, _) = site
        .send("PUT", &uri, Some(json!({"name": "Filler"})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = site
        .send(
            "PUT",
            &uri,
            Some(json!({"name": "Mixer", "interval_ms": 500})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "its own name is free: {body}");
}

#[tokio::test]
async fn a_project_import_links_and_polls_the_plc() {
    let (url, _) = runtime(&[("speed", 12.5)]).await;
    let site = site().await;
    let project = format!(
        r#"
format: voltrus-project/1
voltrus_plc_devices:
- name: Mixer
  url: {url}
  transport: websocket
  interval_ms: 100
  tags:
  - {{variable_name: speed, display_name: Motor speed}}
tags:
- {{key: 'voltrus_plc_Mixer:speed', device: Mixer, name: Motor speed, source_type: voltrus-plc}}
"#
    );
    let doc = crate::project_yaml::parse_project_yaml(&project).unwrap();
    let plan = crate::project_yaml::apply_import(
        &site.state.storage,
        &doc,
        crate::project_yaml::Mode::Merge,
    )
    .await
    .unwrap();
    crate::api::project::sync_voltrus_plc_pollers(&site.state, &plan).await;
    site.shows("voltrus_plc_Mixer:speed", 12.5).await;
}

#[tokio::test]
async fn an_unknown_transport_is_refused() {
    let site = site().await;
    let body = json!({"name": "Mixer", "url": "127.0.0.1:1", "transport": "http"});
    let uri = "/api/v1/voltrus-plc/devices";
    let (status, body) = site.send("POST", uri, Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("websocket"), "{body}");
}

/// A database from before the tags were linked, as the old version wrote it.
const OLD: &str = r#"
INSERT INTO voltrus_plc_devices (id,name,url,transport,created_at) VALUES
  (3,'Mixer','x','websocket',0), (4,'Twin','x','websocket',0), (5,'Twin','y','websocket',0),
  (6,'3','z','websocket',0);
INSERT INTO voltrus_plc_tags (device_id,variable_name,display_name,created_at) VALUES
  (3,'speed','Motor speed',0), (4,'a','',0), (5,'a','',0), (6,'level','',0);
INSERT INTO data_sources (id,key,name,min_val,max_val,warn_val,crit_val,base_val,source_type,source_config,device_id) VALUES
  (1,'voltrus_plc_Mixer:speed','Motor speed',0,0,0,0,0,'voltrus-plc','{"low_warn":2}','Mixer'),
  (2,'voltrus_plc_Twin:a','a',0,0,0,0,0,'voltrus-plc','{}','Twin'),
  (3,'voltrus_plc_Gone:b','b',0,0,0,0,0,'voltrus-plc','{}','Gone'),
  (4,'voltrus_plc_3:level','level',0,0,0,0,0,'voltrus-plc','{}','3'),
  (5,'speed','By hand',0,0,0,0,0,'voltrus_plc','{}','3'),
  (6,'other','Other',0,0,0,0,0,'random_walk','{}','Mixer');
INSERT INTO scada_equipment (screen_id,equipment_id,equipment_type,x,y,config) VALUES
  ('s','w','tank',0,0,'{"bindings":{"level":{"kind":"tag","tag":"Mixer/voltrus_plc_Mixer:speed"}}}');
"#;

async fn rows(storage: &Storage, sql: &'static str) -> Vec<String> {
    storage
        .with_conn(move |conn| {
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn tags_of_an_older_version_are_linked_once() {
    let storage = Storage::new_in_memory().unwrap();
    storage
        .with_conn(|conn| Ok(conn.execute_batch(OLD)?))
        .await
        .unwrap();
    for _ in 0..2 {
        storage.link_voltrus_plc_tags().await.unwrap();
        let devices = rows(&storage, "SELECT device_id FROM data_sources ORDER BY id").await;
        assert_eq!(
            devices,
            ["3", "Twin", "Gone", "6", "3", "Mixer"],
            "a shared or missing name stays; a device called 3 is not device id 3"
        );
        let located: Vec<_> = storage
            .list_data_sources(None)
            .await
            .unwrap()
            .iter()
            .filter(|ds| ["3", "6"].contains(&ds.device_id.as_str()))
            .map(|ds| (ds.id, crate::alarm_eval::cache_location(ds).unwrap()))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into_values()
            .collect();
        let at = |device: &str, metric: &str| (device.to_string(), metric.to_string());
        assert_eq!(
            located,
            [
                at("3", "Motor speed"),
                at("6", "level"),
                at("3", "Motor speed")
            ]
        );
        let config = rows(
            &storage,
            "SELECT source_config FROM data_sources WHERE id = 1",
        )
        .await;
        let config: Value = serde_json::from_str(&config[0]).unwrap();
        assert_eq!(
            config,
            json!({"low_warn": 2, "variable": "speed", "tag": "Motor speed"})
        );
        let widget = rows(&storage, "SELECT config FROM scada_equipment").await;
        assert!(
            widget[0].contains("\"3/voltrus_plc_Mixer:speed\""),
            "the screen follows its tag: {widget:?}"
        );
    }
}
