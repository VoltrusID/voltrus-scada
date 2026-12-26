//! The project wizard against a simulated Modbus PLC: what it says it set up
//! is polled, and what it could not set up it does not report as done.

use super::*;
use http::StatusCode;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_modbus::prelude::*;
use tokio_modbus::server::tcp::{Server, accept_tcp_connection};

/// Holding registers by offset; the rest of `readable` reads 0, anything
/// outside it is refused.
#[derive(Clone)]
struct Plc {
    registers: Arc<HashMap<u16, u16>>,
    readable: std::ops::RangeInclusive<u16>,
}

impl tokio_modbus::server::Service for Plc {
    type Request = Request<'static>;
    type Response = Response;
    type Exception = ExceptionCode;
    type Future = std::future::Ready<Result<Response, ExceptionCode>>;

    fn call(&self, request: Self::Request) -> Self::Future {
        std::future::ready(match request {
            Request::ReadHoldingRegisters(addr, count) => {
                let last = addr as u32 + count as u32 - 1;
                if self.readable.contains(&addr) && last <= *self.readable.end() as u32 {
                    Ok(Response::ReadHoldingRegisters(
                        (addr..=last as u16)
                            .map(|a| self.registers.get(&a).copied().unwrap_or(0))
                            .collect(),
                    ))
                } else {
                    Err(ExceptionCode::IllegalDataAddress)
                }
            }
            _ => Err(ExceptionCode::IllegalFunction),
        })
    }
}

/// Start a PLC and return its port.
async fn plc(
    registers: impl IntoIterator<Item = (u16, u16)>,
    readable: std::ops::RangeInclusive<u16>,
) -> u16 {
    let plc = Plc {
        registers: Arc::new(registers.into_iter().collect()),
        readable,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        Server::new(listener)
            .serve(
                &|stream, addr| {
                    let plc = plc.clone();
                    async move { accept_tcp_connection(stream, addr, move |_| Ok(Some(plc.clone()))) }
                },
                |e| eprintln!("PLC connection: {e}"),
            )
            .await
            .unwrap();
    });
    port
}

/// 50.0 as a float behind an odd offset, and a 16-bit 7.
const VALUES: [(u16, u16); 2] = [(30769, 0x4248), (30775, 7)];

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

    async fn create(&self, body: Value) -> (StatusCode, Value) {
        self.send("POST", "/api/v1/wizard/create", Some(body)).await
    }

    async fn get(&self, uri: &str) -> Value {
        let (status, body) = self.send("GET", uri, None).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        body
    }

    /// Nothing is left behind by a wizard that failed.
    async fn assert_empty(&self) {
        let s = &self.state.storage;
        assert!(s.list_modbus_devices().await.unwrap().is_empty());
        assert!(s.list_data_sources(None).await.unwrap().is_empty());
        assert!(s.list_devices().await.unwrap().is_empty());
    }

    /// The value the live screens show for tag `key`, once it is good.
    async fn live(&self, key: &str) -> f64 {
        live(&self.state.storage, &self.state.cache, key).await
    }
}

async fn live(storage: &Storage, cache: &DeviceCache, key: &str) -> f64 {
    let sources = storage.list_data_sources(None).await.unwrap();
    for _ in 0..100 {
        let snapshots = cache.get_all().await;
        let row = crate::api::data::evaluate_data_sources(&sources, &snapshots, 0.0)
            .into_iter()
            .find(|d| d.key == key)
            .unwrap_or_else(|| panic!("no tag {key}"));
        if row.quality == crate::quality::Quality::Good {
            assert_eq!(row.status, "normal", "{key}");
            return row.value;
        }
        assert!(row.value.is_nan(), "{key} shows a value before it was read");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{key} was never read");
}

/// The body Quick Start sends.
fn quick_start(port: u16, start: u16, end: u16) -> Value {
    json!({
        "template_id": null, "template_source": "vertical", "industry": "",
        "device": {
            "id": null, "protocol": "modbus", "address": "127.0.0.1", "port": port,
            "unit_id": 1, "auto_scan": true,
            "scan": {"register_area": "holding", "start_address": start, "end_address": end, "scan_delay_ms": 1}
        },
        "instance_counts": {"n": 4}, "generate_dashboard": true, "generate_alarms": true
    })
}

#[tokio::test]
async fn quick_start_reads_real_values_and_survives_a_restart() {
    let site = site().await;
    let port = plc(VALUES, 0..=65535).await;
    let (status, made) = site.create(quick_start(port, 30700, 30799)).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["success"], true, "{made}");
    assert_eq!(made["device_id"], "modbus_127_0_0_1");
    assert_eq!(made["screen_id"], "modbus_127_0_0_1");
    assert_eq!(made["tags_created"], 2, "zeros are left out: {made}");
    assert_eq!(made["tags_discovered"], 2);
    assert!(
        made["next_steps"][0].as_str().unwrap().contains("read 0"),
        "{made}"
    );

    // Listed and polling.
    let devices = site.get("/api/v1/modbus-devices").await;
    assert_eq!(devices[0]["port"], port, "{devices}");
    assert_eq!(devices[0]["name"], "Modbus 127.0.0.1");
    assert_eq!(devices[0]["register_count"], 2);
    let polled = site.get("/api/v1/modbus-devices/status").await;
    assert!(polled.to_string().contains("modbus_127_0_0_1"), "{polled}");
    assert_eq!(site.live("modbus_127_0_0_1.holding_30769").await, 50.0);
    // Offsets 30774 and 30775 read as one 32-bit number.
    assert_eq!(site.live("modbus_127_0_0_1.holding_30774").await, 7.0);

    // The dashboard holds the tags.
    let screens = site.get("/api/v1/screens").await;
    assert_eq!(screens[0]["name"], "Modbus 127.0.0.1", "{screens}");
    let shown = site
        .get("/api/v1/screens/modbus_127_0_0_1/data-sources")
        .await;
    assert_eq!(shown.as_array().unwrap().len(), 2, "{shown}");

    // A server starting on this database polls it as the first one did.
    let cache = DeviceCache::new();
    let pollers = PollerManager::new(
        cache.clone(),
        site.state.storage.clone(),
        crate::network::NetworkManager::new(vec![]),
    );
    for config in site.state.storage.get_all_device_configs().await.unwrap() {
        pollers.start(config).await;
    }
    let key = "modbus_127_0_0_1.holding_30769";
    assert_eq!(live(&site.state.storage, &cache, key).await, 50.0);
}

#[tokio::test]
async fn a_second_plc_gets_its_own_device_and_the_same_one_is_refused() {
    let site = site().await;
    let first = plc([(3, 11)], 0..=65535).await;
    let second = plc([(3, 22)], 0..=65535).await;
    for port in [first, second] {
        let (status, made) = site.create(quick_start(port, 0, 19)).await;
        assert_eq!(status, StatusCode::OK, "{made}");
    }
    // Offsets 2 and 3 read as one 32-bit number.
    assert_eq!(site.live("modbus_127_0_0_1.holding_2").await, 11.0);
    assert_eq!(site.live("modbus_127_0_0_1_2.holding_2").await, 22.0);
    let screens = site.get("/api/v1/screens").await;
    assert_eq!(screens[1]["name"], "Modbus 127.0.0.1 (2)", "{screens}");

    let (status, body) = site.create(quick_start(first, 0, 19)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap().contains("already set up"));
}

#[tokio::test]
async fn a_dead_quick_start_of_an_older_version_is_left_alone() {
    let site = site().await;
    let s = &site.state.storage;
    s.create_device("modbus_", " — MODBUS", 0).await.unwrap();
    s.create_data_source(
        "modbus_:holding_40001",
        "holding_40001",
        "",
        "",
        0.0,
        100.0,
        0.0,
        0.0,
        0.0,
        0,
        2,
        "modbus",
        "{}",
        "modbus_",
        None,
        "gauge",
    )
    .await
    .unwrap();
    let port = plc(VALUES, 0..=65535).await;
    let (status, made) = site.create(quick_start(port, 30769, 30776)).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["device_id"], "modbus_127_0_0_1");
    assert!(s.device_exists("modbus_").await.unwrap());
    assert_eq!(s.list_data_sources(None).await.unwrap().len(), 3);
}

#[tokio::test]
async fn a_plc_that_cannot_be_read_is_an_error_and_nothing_is_made() {
    let site = site().await;
    // Nothing listens there.
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    // Accepts the connection, never answers.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent_port = silent.local_addr().unwrap().port();
    let held = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok(c) = silent.accept().await {
            held.push(c);
        }
    });
    let zeros = plc([], 0..=65535).await;
    let refusing = plc(VALUES, 30769..=30788).await;
    for (port, status, says) in [
        (closed, StatusCode::BAD_GATEWAY, "Could not read the PLC"),
        (silent_port, StatusCode::BAD_GATEWAY, "does not answer"),
        (zeros, StatusCode::UNPROCESSABLE_ENTITY, "reads 0"),
        (refusing, StatusCode::UNPROCESSABLE_ENTITY, "does not let"),
    ] {
        let (got, body) = site.create(quick_start(port, 0, 99)).await;
        assert_eq!(got, status, "{body}");
        let error = body["error"].as_str().unwrap();
        assert!(
            error.contains(says) && error.contains("Nothing was set up"),
            "{error}"
        );
        site.assert_empty().await;
    }
    held.abort();

    for (start, end, address) in [(10, 5, "127.0.0.1"), (0, 5, "plc.local")] {
        let mut body = quick_start(zeros, start, end);
        body["device"]["address"] = json!(address);
        let (status, body) = site.create(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        site.assert_empty().await;
    }
}

#[tokio::test]
async fn registers_that_read_zero_can_be_included_up_to_the_last_address() {
    let site = site().await;
    let port = plc([], 0..=65535).await;
    let mut body = quick_start(port, 65530, 65535);
    body["device"]["scan"]["include_zero"] = json!(true);
    let (status, made) = site.create(body).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["tags_created"], 6, "{made}");
    assert_eq!(site.live("modbus_127_0_0_1.holding_65535").await, 0.0);
}

#[tokio::test]
async fn the_limit_of_one_scan_is_explained() {
    let site = site().await;
    let port = plc((0..300).map(|a| (a, 20000)), 0..=65535).await;
    // 20000,20000 reads as a float above the plausible range: 300 values.
    let (status, made) = site.create(quick_start(port, 0, 299)).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["tags_discovered"], 300, "{made}");
    assert_eq!(made["tags_created"], 200);
    let warning = made["warnings"][0].as_str().unwrap();
    assert!(
        warning.contains("300") && warning.contains("200"),
        "{warning}"
    );
}

/// Quick Start's body for the wastewater template.
fn wastewater(port: u16) -> Value {
    let mut body = quick_start(port, 0, 99);
    body["industry"] = json!("Water/Wastewater");
    body["template_id"] = json!("wastewater_treatment");
    body["instance_counts"] = json!({"n": 2});
    body
}

#[tokio::test]
async fn a_template_is_made_without_the_plc_and_says_what_is_missing() {
    let site = site().await;
    let (status, made) = site.create(wastewater(1)).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["success"], false, "{made}");
    assert_eq!(made["device_id"], "vt_water_wastewater");
    assert!(made["tags_created"].as_u64().unwrap() > 0);
    let warnings = made["warnings"].to_string();
    assert!(warnings.contains("Could not read the PLC"), "{warnings}");
    assert!(warnings.contains("no register address"), "{warnings}");
    let screen = made["screen_id"].as_str().unwrap();
    assert!(site.state.storage.device_exists(screen).await.unwrap());
    // The PLC's address is kept, so it is polled once it is there; running
    // the template again keeps that device.
    for _ in 0..2 {
        let devices = site.state.storage.list_modbus_devices().await.unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "vt_water_wastewater");
        let (status, again) = site.create(wastewater(1)).await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(again["tags_created"], 0, "{again}");
    }
    // Another PLC gets tags of its own.
    let (_, other) = site.create(wastewater(2)).await;
    assert_eq!(other["device_id"], "vt_water_wastewater_2", "{other}");
    assert!(other["tags_created"].as_u64().unwrap() > 0, "{other}");
}

#[tokio::test]
async fn a_template_tag_reads_the_register_named_like_it() {
    let site = site().await;
    // 7.0 as a float at offset 10.
    let port = plc([(10, 0x40E0)], 0..=65535).await;
    let mut body = wastewater(port);
    body["device"]["auto_scan"] = json!(false);
    let (status, made) = site.create(body).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let (status, body) = site
        .send(
            "PUT",
            "/api/v1/modbus-devices/vt_water_wastewater/registers",
            Some(json!({"registers": [{
                "name": "PH-1", "offset": 10, "register_type": "float32", "register_area": "holding", "scale": 1.0
            }]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(site.live("vt_water_wastewater:PH-1").await, 7.0);
}

#[tokio::test]
async fn a_feed_template_run_again_adds_no_second_set_of_tags() {
    let site = site().await;
    let feeds = site.get("/api/v1/wizard/feed-templates").await;
    let mut body = quick_start(0, 0, 0);
    body["template_id"] = feeds["templates"][0]["id"].clone();
    body["template_source"] = json!("feed");
    body["industry"] = json!("Energy");
    body["device"]["protocol"] = json!("simulation");
    let (_, first) = site.create(body.clone()).await;
    assert!(first["tags_created"].as_u64().unwrap() > 0, "{first}");
    let (_, again) = site.create(body).await;
    assert_eq!(again["tags_created"], 0, "{again}");
}

#[tokio::test]
async fn a_simulated_template_shows_values() {
    let site = site().await;
    let mut body = wastewater(0);
    body["device"]["protocol"] = json!("simulation");
    let (status, made) = site.create(body).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let sources = site.state.storage.list_data_sources(None).await.unwrap();
    assert!(!sources.is_empty());
    let rows = crate::api::data::evaluate_data_sources(&sources, &[], 1000.0);
    assert!(rows.iter().all(|r| r.value.is_finite()));
    assert!(
        site.state
            .storage
            .list_modbus_devices()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn what_the_wizard_cannot_do_is_refused_before_anything_is_made() {
    let site = site().await;
    let mut unknown = wastewater(1);
    unknown["template_id"] = json!("wastewater-treatment");
    let mut mixed = wastewater(4840);
    mixed["device"]["protocol"] = json!("opcua");
    let mut many = wastewater(1);
    many["instance_counts"] = json!({"n": 5000});
    let mut mqtt = quick_start(1883, 0, 0);
    mqtt["device"]["protocol"] = json!("mqtt");
    let mut bacnet = quick_start(47808, 0, 0);
    bacnet["device"]["protocol"] = json!("bacnet");
    for (body, says) in [
        (unknown, "no vertical template"),
        (mixed, "Modbus tags"),
        (many, "must be 1-"),
        (mqtt, "cannot connect"),
        (bacnet, "device instance"),
    ] {
        let (status, body) = site.create(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains(says), "{body}");
        site.assert_empty().await;
    }
}

#[tokio::test]
async fn other_protocols_save_a_device_and_say_whether_it_answers() {
    let site = site().await;
    let there = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let open = there.local_addr().unwrap().port();
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    for (protocol, id, list) in [
        ("opcua", "opcua_1", "/api/v1/opcua/devices"),
        ("s7", "s7_1", "/api/v1/s7/devices"),
        ("ethernet_ip", "enip_1", "/api/v1/enip/devices"),
        ("dnp3", "dnp3_1", "/api/v1/dnp3/devices"),
        ("bacnet", "bacnet_1", "/api/v1/bacnet/devices"),
    ] {
        // BACnet is UDP: there is no port to try.
        let answers = protocol != "dnp3";
        let mut body = quick_start(if answers { open } else { closed }, 0, 0);
        body["industry"] = json!("Energy");
        body["device"]["protocol"] = json!(protocol);
        body["device"]["auto_scan"] = json!(false);
        body["device"]["station"] = json!(3);
        let (status, made) = site.create(body).await;
        assert_eq!(status, StatusCode::OK, "{protocol}: {made}");
        assert_eq!(made["device_id"], id);
        assert_eq!(made["success"], answers, "{protocol}: {made}");
        let said = made["warnings"].to_string().contains("Nothing answers");
        assert_eq!(said, !answers, "{protocol}: {made}");
        let devices = site.get(list).await.to_string();
        assert!(
            devices.contains(&format!("energy_{protocol}_127_0_0_1")),
            "{protocol}: {devices}"
        );
        if protocol == "s7" {
            assert!(devices.contains("\"slot\":3"), "{devices}");
        }
    }
    // No empty screens are left behind.
    assert!(site.state.storage.list_devices().await.unwrap().is_empty());
}
