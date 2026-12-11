//! What a script reaches through `tags`, `use` and `log`: the [`TagHost`] the
//! script engine calls, and [`AppTagHost`], the server's.
//!
//! A script runs on a thread of its own (QuickJS runtimes are not `Send`); the
//! host answers it synchronously by running the async work on the server's
//! runtime (`Handle::block_on`), under the script's CPU deadline.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::{TagQuery, TagSnapshot};

/// The tag API as a script sees it. Every call takes and returns JSON text;
/// an error is `{"__error": "..."}`.
pub trait TagHost: Send + Sync {
    /// The latest value of `key`, or `null`.
    fn get(&self, key: &str) -> Value;
    /// Tags matching a query ([`TagQuery`] as JSON).
    fn find(&self, query: &str) -> Value;
    /// Equipment instances of a type (all when `type_id` is empty).
    fn instances(&self, type_id: &str) -> Value;
    /// Write through the command queue: `{"tag", "value", "reason"?}`.
    fn write(&self, request: &str) -> Value;
    /// Register a subscription (`{"keys"|"query", "opts"}`); answers its id.
    /// Only scripts that run as a service may subscribe.
    fn subscribe(&self, spec: &str) -> Value;
    /// The source of the shared module `name` (another script), checked like
    /// any script source.
    fn module(&self, name: &str) -> Value;
    /// A line in the server log, under the script's name.
    fn log(&self, line: &str);
}

/// An error answer of the host.
pub fn host_error(message: impl std::fmt::Display) -> Value {
    json!({"__error": message.to_string()})
}

/// A subscription a service script asked for at its top level.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct SubSpec {
    #[serde(default)]
    pub keys: Option<Vec<String>>,
    #[serde(default)]
    pub query: Option<TagQuery>,
    #[serde(default)]
    pub opts: SubOpts,
    /// Given by the host.
    #[serde(default)]
    pub id: u32,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubOpts {
    #[serde(default)]
    pub deadband: Option<f64>,
    #[serde(default)]
    pub min_interval_ms: Option<u64>,
}

/// How [`AppTagHost`] treats writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// Queue them (a flow's script, a service).
    Queue,
    /// Check the write policy and report what would be written (the script
    /// editor's Test button).
    DryRun,
}

/// The server's tag host for one script run or one service.
pub struct AppTagHost {
    pub storage: crate::storage::Storage,
    pub cache: crate::cache::DeviceCache,
    /// The published snapshot, when there is one (see `WsManager::tag_receiver`).
    pub published: Option<tokio::sync::watch::Receiver<Arc<TagSnapshot>>>,
    pub handle: tokio::runtime::Handle,
    /// The script's name: writes are made as `script:<name>`, logs carry it.
    pub script: String,
    pub writes: WriteMode,
    /// `Some` for a service: subscriptions are collected here.
    pub subscriptions: Option<Mutex<Vec<SubSpec>>>,
    /// A snapshot built for this run when none is published or it is old.
    own: Mutex<Option<Arc<TagSnapshot>>>,
}

/// A published snapshot older than this is not used by a one-shot run.
const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(2);

impl AppTagHost {
    pub fn new(
        storage: crate::storage::Storage,
        cache: crate::cache::DeviceCache,
        published: Option<tokio::sync::watch::Receiver<Arc<TagSnapshot>>>,
        handle: tokio::runtime::Handle,
        script: String,
    ) -> Self {
        Self {
            storage,
            cache,
            published,
            handle,
            script,
            writes: WriteMode::Queue,
            subscriptions: None,
            own: Mutex::new(None),
        }
    }

    /// The newest snapshot: the published one when it is fresh (always, for
    /// a service: the broadcaster keeps it so), else one built now.
    pub fn snapshot(&self) -> Arc<TagSnapshot> {
        if let Some(rx) = &self.published {
            let snap = rx.borrow().clone();
            let fresh = snap.built_at.is_some_and(|t| t.elapsed() < MAX_AGE);
            if fresh || self.subscriptions.is_some() && snap.built_at.is_some() {
                return snap;
            }
        }
        let mut own = self.own.lock().unwrap();
        if let Some(s) = own.as_ref() {
            return s.clone();
        }
        let built = self
            .handle
            .block_on(super::snapshot_now(&self.storage, &self.cache))
            .map(Arc::new)
            .unwrap_or_default();
        *own = Some(built.clone());
        built
    }
}

/// Checks every script source gets (the engine's string rules).
pub fn source_refusal(source: &str) -> Option<&'static str> {
    if source.contains("require(") || source.contains("import ") {
        return Some(
            "Scripts cannot use require() or import statements; use use(\"name\") for shared modules",
        );
    }
    if source.contains("fetch(") || source.contains("XMLHttpRequest") {
        return Some("Scripts cannot make network requests");
    }
    if source.contains("process.") || source.contains("global.") {
        return Some("Scripts cannot access process or global objects");
    }
    None
}

impl TagHost for AppTagHost {
    fn get(&self, key: &str) -> Value {
        self.snapshot()
            .get(key)
            .map(super::value_json)
            .unwrap_or(Value::Null)
    }

    fn find(&self, query: &str) -> Value {
        let q: TagQuery = match serde_json::from_str(query) {
            Ok(q) => q,
            Err(e) => return host_error(format!("tags.find: {e}")),
        };
        let snap = q.quality.is_some().then(|| self.snapshot());
        match self
            .handle
            .block_on(super::find(&self.storage, snap.as_deref(), &q))
        {
            Ok(list) => Value::Array(list),
            Err(e) => host_error(format!("tags.find: {e}")),
        }
    }

    fn instances(&self, type_id: &str) -> Value {
        let t = (!type_id.is_empty()).then_some(type_id);
        match self.handle.block_on(super::instances(&self.storage, t)) {
            Ok(list) => Value::Array(list),
            Err(e) => host_error(format!("tags.instances: {e}")),
        }
    }

    fn write(&self, request: &str) -> Value {
        #[derive(serde::Deserialize)]
        struct Req {
            tag: String,
            value: f64,
            #[serde(default)]
            reason: Option<String>,
        }
        let req: Req = match serde_json::from_str(request) {
            Ok(r) => r,
            Err(e) => return host_error(format!("tags.write: {e}")),
        };
        if !req.value.is_finite() {
            return json!({"status": "rejected", "code": "invalid", "message": "the value must be a finite number"});
        }
        let id = match self.snapshot().get(&req.tag) {
            Some(t) => t.id,
            None => {
                return json!({"status": "rejected", "code": "unknown_tag", "message": format!("no tag {}", req.tag)});
            }
        };
        if !crate::node_role::is_active() {
            return json!({"status": "rejected", "code": "not_active", "message": crate::node_role::NOT_ACTIVE_MESSAGE});
        }
        let username = format!("script:{}", self.script);
        let reason = req
            .reason
            .filter(|r| !r.trim().is_empty())
            .unwrap_or_else(|| format!("script {}", self.script));
        if self.writes == WriteMode::DryRun {
            let check = self
                .handle
                .block_on(crate::flow_engine::node::preview_write_policy(
                    &self.storage,
                    id,
                    req.value,
                ));
            return match check {
                Ok(()) => {
                    json!({"status": "dry_run", "tag": req.tag, "value": req.value, "reason": reason})
                }
                Err(e) => json!({"status": "rejected", "code": "refused", "message": e}),
            };
        }
        let submission = crate::api::commands::TagWriteSubmission {
            tag_id: id,
            value: req.value,
            policy: "immediate".to_string(),
            scheduled_at: None,
            reason: Some(reason),
            command_id: None,
        };
        let res = self
            .handle
            .block_on(crate::api::commands::enqueue_checked_write(
                &self.storage,
                &self.cache,
                &username,
                crate::edition::ActionOrigin::Flow,
                submission,
            ));
        match res {
            Ok(cmd) => json!({"status": "queued", "command": cmd.id}),
            Err(e) => {
                json!({"status": "rejected", "code": crate::api::commands::write_error_code(&e), "message": e.message()})
            }
        }
    }

    fn subscribe(&self, spec: &str) -> Value {
        let Some(subs) = &self.subscriptions else {
            return host_error(
                "tags.subscribe works in service scripts: an enabled script that calls tags.subscribe at its top level runs as a service (docs/scripting.md)",
            );
        };
        let mut spec: SubSpec = match serde_json::from_str(spec) {
            Ok(s) => s,
            Err(e) => return host_error(format!("tags.subscribe: {e}")),
        };
        if spec.keys.is_none() && spec.query.is_none() {
            return host_error("tags.subscribe: give tag keys or a query");
        }
        let mut subs = subs.lock().unwrap();
        if subs.len() >= MAX_SUBSCRIPTIONS {
            return host_error(format!(
                "tags.subscribe: at most {MAX_SUBSCRIPTIONS} subscriptions per script"
            ));
        }
        spec.id = subs.len() as u32 + 1;
        let id = spec.id;
        subs.push(spec);
        json!(id)
    }

    fn module(&self, name: &str) -> Value {
        let found = self
            .handle
            .block_on(self.storage.list_scripts())
            .ok()
            .and_then(|all| all.into_iter().find(|s| s.name == name));
        match found {
            Some(s) if !s.enabled => {
                host_error(format!("use(\"{name}\"): that script is disabled"))
            }
            Some(s) => match source_refusal(&s.source) {
                Some(why) => host_error(format!("use(\"{name}\"): {why}")),
                None => json!(s.source),
            },
            None => host_error(format!("use(\"{name}\"): no script of that name")),
        }
    }

    fn log(&self, line: &str) {
        let line: String = line.chars().take(2000).collect();
        tracing::info!(target: "voltrus::script", "script {}: {line}", self.script);
    }
}

/// Subscriptions one script may hold.
pub const MAX_SUBSCRIPTIONS: usize = 64;
