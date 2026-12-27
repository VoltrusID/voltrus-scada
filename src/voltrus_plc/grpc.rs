//! The gRPC transport of a Voltrus PLC Runtime (the Linux runtime, default
//! port 50051).
//!
//! The service is `plc_runtime.PlcRuntime` of `plc_runtime.proto` in
//! <https://github.com/VoltrusID/voltrus-explorers> (`crates/mt-grpc`). Only
//! the calls and fields used here are written out, so the build needs no
//! `protoc`; numbers and types must match that file.
//!
//! `WatchVariables` pushes one message per variable while the PLC program
//! runs, and nothing at all while it is stopped, so silence is a state this
//! client has to notice itself.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::time::{Instant, MissedTickBehavior};
use tonic::transport::{Channel, Endpoint};
use tonic_prost::ProstCodec;

use super::poller::Backoff;
use super::types::{VoltrusPlcDeviceConfig, metric_names};
use crate::cache::DeviceCache;
use crate::models::{DeviceStatus, WriteResult};
use crate::quality::Quality;

const DEFAULT_PORT: u16 = 50051;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// The messages of `plc_runtime.proto`.
pub(crate) mod pb {
    #[derive(Clone, Copy, PartialEq, prost::Message)]
    pub struct Empty {}

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct RuntimeState {
        /// 1 stopped, 2 running, 3 paused, 4 error.
        #[prost(int32, tag = "1")]
        pub status: i32,
        #[prost(string, tag = "6")]
        pub error_message: String,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct WatchRequest {
        /// Empty: every variable.
        #[prost(string, repeated, tag = "1")]
        pub variable_names: Vec<String>,
        #[prost(uint32, tag = "2")]
        pub interval_ms: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct WriteVariableRequest {
        #[prost(string, tag = "1")]
        pub variable_name: String,
        #[prost(double, tag = "2")]
        pub value: f64,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct WriteVariableResponse {
        #[prost(bool, tag = "1")]
        pub success: bool,
        #[prost(string, tag = "2")]
        pub error_message: String,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct VariableUpdate {
        #[prost(string, tag = "1")]
        pub name: String,
        #[prost(message, optional, tag = "3")]
        pub current: Option<VariableValue>,
        /// `good`, `forced` or `bad`.
        #[prost(string, tag = "4")]
        pub quality: String,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct VariableValue {
        #[prost(oneof = "Value", tags = "1, 2, 3, 4, 5, 6, 7, 8, 9")]
        pub value: Option<Value>,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Value {
        #[prost(bool, tag = "1")]
        Bool(bool),
        #[prost(int32, tag = "2")]
        Int(i32),
        #[prost(int32, tag = "3")]
        Dint(i32),
        #[prost(float, tag = "4")]
        Real(f32),
        #[prost(string, tag = "5")]
        String(String),
        #[prost(uint32, tag = "6")]
        Word(u32),
        #[prost(uint32, tag = "7")]
        Dword(u32),
        #[prost(int32, tag = "8")]
        Time(i32),
        #[prost(uint32, tag = "9")]
        Byte(u32),
    }
}

/// A variable's number; `None` for text (strings, and the enums, arrays and
/// structures the runtime sends as text).
fn number(value: pb::Value) -> Option<f64> {
    Some(match value {
        pb::Value::Bool(b) => f64::from(u8::from(b)),
        pb::Value::Int(v) | pb::Value::Dint(v) | pb::Value::Time(v) => f64::from(v),
        pb::Value::Real(v) => f64::from(v),
        pb::Value::Word(v) | pb::Value::Dword(v) | pb::Value::Byte(v) => f64::from(v),
        pb::Value::String(_) => return None,
    })
}

/// The address of a device's `url`: `host`, `host:port` or `http://host:port`.
fn address(url: &str) -> Result<String> {
    let url = url.trim();
    anyhow::ensure!(
        !url.starts_with("https://"),
        "The PLC runtime's gRPC port has no TLS; use host:port"
    );
    let host = url
        .strip_prefix("http://")
        .unwrap_or(url)
        .trim_end_matches('/');
    let port = host.rsplit_once(':').map(|(_, p)| p.parse::<u16>());
    Ok(match port {
        Some(Ok(_)) => format!("http://{host}"),
        _ => format!("http://{host}:{DEFAULT_PORT}"),
    })
}

struct Client {
    channel: Channel,
}

impl Client {
    async fn connect(url: &str) -> Result<Self> {
        let address = address(url)?;
        let channel = Endpoint::from_shared(address.clone())
            .with_context(|| format!("Invalid PLC runtime address '{url}'"))?
            .connect_timeout(CONNECT_TIMEOUT)
            // A link that dies without a reset is noticed while it is quiet.
            .http2_keep_alive_interval(Duration::from_secs(10))
            .keep_alive_timeout(Duration::from_secs(5))
            .keep_alive_while_idle(true)
            .connect()
            .await
            .with_context(|| format!("Cannot connect to PLC runtime at {address}"))?;
        Ok(Self { channel })
    }

    async fn grpc(&self) -> Result<tonic::client::Grpc<Channel>> {
        let mut grpc = tonic::client::Grpc::new(self.channel.clone());
        grpc.ready().await.context("PLC runtime is not reachable")?;
        Ok(grpc)
    }

    async fn state(&self) -> Result<pb::RuntimeState> {
        let mut grpc = self.grpc().await?;
        let call = grpc.unary(
            tonic::Request::new(pb::Empty {}),
            axum::http::uri::PathAndQuery::from_static("/plc_runtime.PlcRuntime/GetRuntimeState"),
            ProstCodec::<pb::Empty, pb::RuntimeState>::default(),
        );
        let answer = tokio::time::timeout(CALL_TIMEOUT, call)
            .await
            .context("PLC runtime did not answer")??;
        Ok(answer.into_inner())
    }

    /// Watch every variable. The runtime (as of voltrus-explorers
    /// 2026-12-27) keeps one filter for all its watchers, so naming only our
    /// tags would hide the other variables from the PLC editor.
    async fn watch(&self, interval_ms: u64) -> Result<tonic::Streaming<pb::VariableUpdate>> {
        let mut grpc = self.grpc().await?;
        let call = grpc.server_streaming(
            tonic::Request::new(pb::WatchRequest {
                variable_names: Vec::new(),
                interval_ms: u32::try_from(interval_ms).unwrap_or(u32::MAX),
            }),
            axum::http::uri::PathAndQuery::from_static("/plc_runtime.PlcRuntime/WatchVariables"),
            ProstCodec::<pb::WatchRequest, pb::VariableUpdate>::default(),
        );
        let answer = tokio::time::timeout(CALL_TIMEOUT, call)
            .await
            .context("PLC runtime did not answer")??;
        Ok(answer.into_inner())
    }

    /// Why the runtime sends no values.
    async fn silence(&self) -> String {
        match self.state().await {
            Ok(s) => match s.status {
                1 => "its program is stopped".into(),
                2 => "it says its program is running".into(),
                3 => "its program is paused".into(),
                4 => format!("its program is in error: {}", s.error_message),
                other => format!("unknown state {other}"),
            },
            Err(e) => format!("{e:#}"),
        }
    }
}

/// Set a variable once; the PLC program may change it afterwards. A runtime
/// without `WriteVariable` is not written: its only other way is a force,
/// which would keep the program from changing the variable.
pub(super) async fn write(url: &str, name: &str, value: f64) -> Result<WriteResult> {
    let start = Instant::now();
    let client = Client::connect(url).await?;
    let mut grpc = client.grpc().await?;
    let call = grpc.unary(
        tonic::Request::new(pb::WriteVariableRequest {
            variable_name: name.to_string(),
            value,
        }),
        axum::http::uri::PathAndQuery::from_static("/plc_runtime.PlcRuntime/WriteVariable"),
        ProstCodec::<pb::WriteVariableRequest, pb::WriteVariableResponse>::default(),
    );
    let error = match tokio::time::timeout(CALL_TIMEOUT, call).await {
        Ok(Ok(answer)) => {
            let answer = answer.into_inner();
            (!answer.success).then(|| format!("PLC refused the write: {}", answer.error_message))
        }
        Ok(Err(status)) if status.code() == tonic::Code::Unimplemented => Some(
            "This PLC runtime is too old to be written to; update voltrus-runtime on the PLC"
                .into(),
        ),
        Ok(Err(status)) => Some(format!("PLC refused the write: {}", status.message())),
        Err(_) => Some("PLC runtime did not answer; the write may or may not have landed".into()),
    };
    Ok(WriteResult {
        success: error.is_none(),
        device_response: error.is_none().then(|| format!("{name} = {value}")),
        error,
        latency_ms: start.elapsed().as_millis() as u64,
    })
}

/// The last value of each of the device's variables.
struct Readings {
    /// (variable, metric) of the device's tags.
    tags: Vec<(String, String)>,
    wanted: HashSet<String>,
    values: HashMap<String, (f64, Quality, Instant)>,
    /// The first variable received: when it comes again, every variable of
    /// the program has been sent once.
    first: Option<String>,
    complete: bool,
    /// Something arrived since the last publish.
    fresh: bool,
}

impl Readings {
    fn new(config: &VoltrusPlcDeviceConfig) -> Self {
        let tags: Vec<_> = config
            .tags
            .iter()
            .map(|t| t.variable_name.clone())
            .zip(metric_names(&config.tags))
            .collect();
        Self {
            wanted: tags.iter().map(|(v, _)| v.clone()).collect(),
            tags,
            values: HashMap::new(),
            first: None,
            complete: false,
            fresh: false,
        }
    }

    fn take(&mut self, update: pb::VariableUpdate) {
        self.fresh = true;
        if !self.complete {
            match &self.first {
                Some(first) => self.complete = *first == update.name,
                None => self.first = Some(update.name.clone()),
            }
        }
        if !self.wanted.contains(&update.name) {
            return;
        }
        let Some(value) = update.current.and_then(|c| c.value).and_then(number) else {
            return;
        };
        // A forced variable is good: it is the value the program works with.
        let quality = match update.quality.as_str() {
            "bad" => Quality::Bad,
            _ => Quality::implied_by(value),
        };
        self.values
            .insert(update.name, (value, quality, Instant::now()));
        self.complete |= self.values.len() == self.wanted.len();
    }

    /// The metrics to publish, or `None` when nothing new came or the first
    /// round is not complete. A variable that stopped coming (another program
    /// was deployed) is left out, so its tag does not keep an old value.
    fn publish(
        &mut self,
        window: Duration,
    ) -> Option<(HashMap<String, f64>, HashMap<String, Quality>)> {
        if !self.fresh || !self.complete {
            return None;
        }
        self.fresh = false;
        self.values.retain(|_, (_, _, at)| at.elapsed() <= window);
        let mut metrics = HashMap::new();
        let mut quality = HashMap::new();
        for (variable, metric) in &self.tags {
            if let Some((value, q, _)) = self.values.get(variable) {
                metrics.insert(metric.clone(), *value);
                quality.insert(metric.clone(), *q);
            }
        }
        Some((metrics, quality))
    }
}

/// Read a device over gRPC until the task is stopped.
pub(super) async fn poll(config: VoltrusPlcDeviceConfig, cache: DeviceCache) {
    let mut backoff = Backoff::new();
    loop {
        if let Err(e) = session(&config, &cache, &mut backoff).await {
            tracing::warn!("Voltrus PLC {}: {e:#}", config.id);
        }
        cache.set_status(&config.id, DeviceStatus::Offline).await;
        tokio::time::sleep(Duration::from_millis(backoff.next())).await;
    }
}

/// One connection: returns when it fails or the runtime ends the stream.
async fn session(
    config: &VoltrusPlcDeviceConfig,
    cache: &DeviceCache,
    backoff: &mut Backoff,
) -> Result<()> {
    let client = Client::connect(&config.url).await?;
    let mut stream = client.watch(config.interval_ms).await?;
    tracing::info!("Voltrus PLC {} connected (grpc)", config.id);

    let interval = Duration::from_millis(config.interval_ms.max(1));
    let window = (interval * 3).max(Duration::from_secs(2));
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut readings = Readings::new(config);
    let mut last = Instant::now();
    let mut silent = false;
    loop {
        tokio::select! {
            update = stream.message() => match update.context("PLC runtime stream failed")? {
                Some(update) => {
                    readings.take(update);
                    last = Instant::now();
                }
                None => anyhow::bail!("PLC runtime closed the stream"),
            },
            _ = tick.tick() => {
                if let Some((metrics, quality)) = readings.publish(window) {
                    backoff.reset();
                    silent = false;
                    cache
                        .update_with_quality(&config.id, metrics, quality, false)
                        .await;
                } else if !silent && last.elapsed() > window {
                    silent = true;
                    cache.set_status(&config.id, DeviceStatus::Offline).await;
                    let why = client.silence().await;
                    tracing::warn!("Voltrus PLC {} sends no values: {why}", config.id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use axum::extract::{Request, State};
    use axum::routing::post;
    use tokio::sync::broadcast;

    #[test]
    fn addresses() {
        for (url, expect) in [
            ("10.0.0.5", "http://10.0.0.5:50051"),
            ("10.0.0.5:7000", "http://10.0.0.5:7000"),
            (" http://plc.local:50051/ ", "http://plc.local:50051"),
        ] {
            assert_eq!(address(url).unwrap(), expect);
        }
        assert!(address("https://plc.local").is_err());
    }

    /// A stand-in for the runtime: what is sent on `updates` goes to every
    /// watcher, as the real one does.
    #[derive(Clone)]
    struct Runtime {
        updates: broadcast::Sender<pb::VariableUpdate>,
        watched: Arc<Mutex<Vec<pb::WatchRequest>>>,
    }

    async fn state(req: Request) -> axum::http::Response<tonic::body::Body> {
        let service = tower::service_fn(|_: tonic::Request<pb::Empty>| async {
            Ok::<_, tonic::Status>(tonic::Response::new(pb::RuntimeState {
                status: 1,
                error_message: String::new(),
            }))
        });
        tonic::server::Grpc::new(ProstCodec::<pb::RuntimeState, pb::Empty>::default())
            .unary(service, req)
            .await
    }

    async fn watch(
        State(rt): State<Runtime>,
        req: Request,
    ) -> axum::http::Response<tonic::body::Body> {
        let service = tower::service_fn(move |req: tonic::Request<pb::WatchRequest>| {
            let rt = rt.clone();
            async move {
                rt.watched.lock().unwrap().push(req.into_inner());
                let rx = rt.updates.subscribe();
                let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                    let update = rx.recv().await.ok()?;
                    Some((Ok::<_, tonic::Status>(update), rx))
                });
                Ok::<_, tonic::Status>(tonic::Response::new(Box::pin(stream)))
            }
        });
        tonic::server::Grpc::new(ProstCodec::<pb::VariableUpdate, pb::WatchRequest>::default())
            .server_streaming(service, req)
            .await
    }

    async fn runtime() -> (String, Runtime) {
        let rt = Runtime {
            updates: broadcast::channel(256).0,
            watched: Default::default(),
        };
        let app = axum::Router::new()
            .route("/plc_runtime.PlcRuntime/GetRuntimeState", post(state))
            .route("/plc_runtime.PlcRuntime/WatchVariables", post(watch))
            .with_state(rt.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, rt)
    }

    fn update(name: &str, value: pb::Value, quality: &str) -> pb::VariableUpdate {
        pb::VariableUpdate {
            name: name.into(),
            current: Some(pb::VariableValue { value: Some(value) }),
            quality: quality.into(),
        }
    }

    fn config(url: String) -> VoltrusPlcDeviceConfig {
        let tag = |id: i64, variable: &str, display: &str| {
            serde_json::json!({"id": id, "device_id": 1, "variable_name": variable,
                "display_name": display, "data_type": "", "created_at": 0})
        };
        serde_json::from_value(serde_json::json!({
            "id": "1", "url": url, "transport": "grpc", "interval_ms": 50,
            "tags": [tag(1, "speed", "Motor speed"), tag(2, "run", ""), tag(3, "label", ""),
                     tag(4, "sensor", "")]
        }))
        .unwrap()
    }

    async fn until(what: &str, mut ok: impl AsyncFnMut() -> bool) {
        for _ in 0..200 {
            if ok().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    #[tokio::test]
    async fn reads_values_and_goes_offline_when_the_program_stops() {
        let (url, rt) = runtime().await;
        let cache = DeviceCache::new();
        let task = tokio::spawn(crate::voltrus_plc::poll_voltrus_plc_device(
            config(url),
            cache.clone(),
        ));
        until("the watch", async || !rt.watched.lock().unwrap().is_empty()).await;
        {
            let watched = rt.watched.lock().unwrap();
            assert!(
                watched[0].variable_names.is_empty(),
                "other watchers keep theirs"
            );
            assert_eq!(watched[0].interval_ms, 50);
        }

        let scan = |speed: f32| {
            for u in [
                update("speed", pb::Value::Real(speed), "good"),
                update("run", pb::Value::Bool(true), "forced"),
                update("label", pb::Value::String("batch 7".into()), "good"),
                update("sensor", pb::Value::Dint(-5), "bad"),
                update("other", pb::Value::Word(1), "good"),
            ] {
                let _ = rt.updates.send(u);
            }
        };
        until("the values", async || {
            scan(12.5);
            cache.get_device_metric("1", "Motor speed").await == Some(12.5)
        })
        .await;
        let snaps = cache.get_all().await;
        let snap = snaps.iter().find(|s| s.device_id == "1").unwrap();
        assert_eq!(snap.status, DeviceStatus::Online);
        assert_eq!(snap.metrics.get("run"), Some(&1.0));
        assert_eq!(
            snap.quality_of("run"),
            Quality::Good,
            "a forced value is in use"
        );
        assert_eq!(snap.quality_of("sensor"), Quality::Bad);
        assert!(!snap.metrics.contains_key("label"), "text is not a number");
        assert!(!snap.metrics.contains_key("other"), "no tag reads it");

        // The runtime stays up but sends nothing: the last value is not current.
        until("offline", async || !cache.is_device_online("1").await).await;
        until("values again", async || {
            scan(13.5);
            cache.is_device_online("1").await
                && cache.get_device_metric("1", "Motor speed").await == Some(13.5)
        })
        .await;
        assert_eq!(
            rt.watched.lock().unwrap().len(),
            1,
            "on the same connection"
        );
        task.abort();
    }

    #[tokio::test]
    async fn a_variable_the_program_no_longer_has_is_dropped() {
        let mut readings = Readings::new(&config(String::new()));
        let window = Duration::from_millis(80);
        readings.take(update("speed", pb::Value::Real(1.0), "good"));
        assert!(
            readings.publish(window).is_none(),
            "the first round is not over"
        );
        readings.take(update("run", pb::Value::Bool(false), "good"));
        readings.take(update("speed", pb::Value::Real(2.0), "good"));
        let (metrics, _) = readings.publish(window).unwrap();
        assert_eq!(metrics.get("Motor speed"), Some(&2.0));
        assert_eq!(metrics.get("run"), Some(&0.0));
        assert!(readings.publish(window).is_none(), "nothing new");

        tokio::time::sleep(Duration::from_millis(120)).await;
        readings.take(update("run", pb::Value::Bool(true), "good"));
        let (metrics, _) = readings.publish(window).unwrap();
        assert_eq!(metrics.get("run"), Some(&1.0));
        assert!(!metrics.contains_key("Motor speed"));
    }

    async fn write_one(req: Request) -> axum::http::Response<tonic::body::Body> {
        let service =
            tower::service_fn(|req: tonic::Request<pb::WriteVariableRequest>| async move {
                let req = req.into_inner();
                let ok = req.variable_name == "speed" && req.value == 10.7;
                Ok::<_, tonic::Status>(tonic::Response::new(pb::WriteVariableResponse {
                    success: ok,
                    error_message: if ok { "" } else { "Variable not found" }.into(),
                }))
            });
        let codec = ProstCodec::<pb::WriteVariableResponse, pb::WriteVariableRequest>::default();
        tonic::server::Grpc::new(codec).unary(service, req).await
    }

    #[tokio::test]
    async fn writes_one_variable_and_says_why_it_was_refused() {
        let app =
            axum::Router::new().route("/plc_runtime.PlcRuntime/WriteVariable", post(write_one));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let result = crate::voltrus_plc::write_tag(&url, "grpc", "speed", 10.7).await;
        assert!(result.success, "{:?}", result.error);
        let result = crate::voltrus_plc::write_tag(&url, "grpc", "gone", 10.7).await;
        assert!(!result.success);
        assert!(result.error.unwrap().contains("Variable not found"));
    }

    #[tokio::test]
    async fn an_old_runtime_is_not_written_by_force() {
        // As tonic answers a call the service does not have.
        let app = axum::Router::new().fallback(|| async {
            axum::http::Response::builder()
                .header("content-type", "application/grpc")
                .header("grpc-status", "12")
                .body(axum::body::Body::empty())
                .unwrap()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let result = crate::voltrus_plc::write_tag(&url, "grpc", "speed", 1.0).await;
        assert!(!result.success);
        let error = result.error.unwrap();
        assert!(error.contains("too old"), "{error}");
    }
}
