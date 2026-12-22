//! Sandboxed script engine for flow-engine Script nodes.
//!
//! Backed by QuickJS (`rquickjs`) — replaces the previous `boa_engine` backend
//! (boa pulled ~70 MB RSS; QuickJS is ~2 MB). The public interface is unchanged:
//! `execute_script` / `validate_syntax` / `ScriptResult`, so the flow-engine
//! Script node and its tests need no changes.
//!
//! Per-call model (matches the previous boa backend): spawn a std thread, build a
//! fresh QuickJS `Runtime` + `Context` on it (QuickJS runtimes are `!Send`), and
//! enforce the CPU deadline via `recv_timeout` on the caller side plus a runtime
//! interrupt handler on the worker side (so infinite loops actually terminate).
//!
//! Sandbox: no `require`/`import`/network/global access (string-blocked up front,
//! same rules as before); QuickJS `Context::full` provides only ES intrinsics.
//! Input is injected as a global `input` object (via `JSON.parse`); a script may
//! define `main(input)` whose return is JSON-serialized as the output.

use serde_json::Value;
use std::sync::Arc;

use crate::tag_api::TagHost;

#[derive(Debug, Clone)]
pub struct ScriptResult {
    pub success: bool,
    pub output: Option<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
}

#[cfg(feature = "scripts")]
use std::time::{Duration, Instant};

/// Fewest and most milliseconds of CPU a script may be given.
pub const CPU_LIMIT_MS: std::ops::RangeInclusive<i64> = 1..=10_000;
/// Smallest and largest QuickJS heap a script may be given, in bytes.
pub const MEMORY_LIMIT_BYTES: std::ops::RangeInclusive<i64> = 65_536..=67_108_864;

/// Stored limits clamped to [`CPU_LIMIT_MS`] and [`MEMORY_LIMIT_BYTES`]: a
/// negative value (which used to become "unlimited" when cast to `u64`) takes
/// the smallest allowed, a huge one the largest.
pub fn clamp_limits(cpu_limit_ms: i64, memory_limit_bytes: i64) -> (i64, i64) {
    (
        cpu_limit_ms.clamp(*CPU_LIMIT_MS.start(), *CPU_LIMIT_MS.end()),
        memory_limit_bytes.clamp(*MEMORY_LIMIT_BYTES.start(), *MEMORY_LIMIT_BYTES.end()),
    )
}

/// [`execute_script`] with the limits clamped, on a blocking thread so the
/// async runtime keeps serving while the script runs.
pub async fn run_script(
    source: String,
    input: Value,
    cpu_limit_ms: i64,
    memory_limit_bytes: i64,
) -> ScriptResult {
    run_script_with(source, input, cpu_limit_ms, memory_limit_bytes, None).await
}

/// [`run_script`] with the tag API when `host` is given.
pub async fn run_script_with(
    source: String,
    input: Value,
    cpu_limit_ms: i64,
    memory_limit_bytes: i64,
    host: Option<Arc<dyn TagHost>>,
) -> ScriptResult {
    let (cpu, mem) = clamp_limits(cpu_limit_ms, memory_limit_bytes);
    tokio::task::spawn_blocking(move || {
        execute_script_with(&source, &input, cpu as u64, mem as u64, host)
    })
    .await
    .unwrap_or_else(|e| ScriptResult {
        success: false,
        output: None,
        error: Some(format!("Script execution failed: {e}")),
        duration_ms: 0,
    })
}

/// [`validate_syntax`] on a blocking thread.
pub async fn check_syntax(source: String) -> Option<String> {
    tokio::task::spawn_blocking(move || validate_syntax(&source))
        .await
        .unwrap_or_else(|e| Some(format!("syntax check failed: {e}")))
}

/// Check JS syntax without running anything: the source is compiled only
/// (QuickJS `JS_EVAL_FLAG_COMPILE_ONLY`), under a memory limit. Returns None
/// if it compiles.
#[cfg(feature = "scripts")]
pub fn validate_syntax(source: &str) -> Option<String> {
    if source.trim().is_empty() {
        return Some("Script source is empty".to_string());
    }
    use rquickjs::{Context, Runtime, qjs};
    let Ok(c_source) = std::ffi::CString::new(source) else {
        return Some("Script source contains a NUL character".to_string());
    };
    let runtime = match Runtime::new() {
        Ok(r) => r,
        Err(e) => return Some(format!("runtime init failed: {e}")),
    };
    runtime.set_memory_limit(*MEMORY_LIMIT_BYTES.end() as usize);
    runtime.set_max_stack_size(2 * 1024 * 1024);
    let ctx = match Context::full(&runtime) {
        Ok(c) => c,
        Err(e) => return Some(format!("context init failed: {e}")),
    };
    ctx.with(|c| -> Option<String> {
        let flags = (qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_COMPILE_ONLY) as _;
        // SAFETY: the context is live for this closure; the source and file
        // name are NUL-terminated and outlive the call; the returned value is
        // owned and handed to `Value`, which frees it on drop.
        let compiled = unsafe {
            let raw = qjs::JS_Eval(
                c.as_raw().as_ptr(),
                c_source.as_ptr(),
                source.len() as _,
                c"<script>".as_ptr(),
                flags,
            );
            rquickjs::Value::from_raw(c.clone(), raw)
        };
        if !compiled.is_exception() {
            return None;
        }
        let caught = c.catch();
        Some(match caught.as_exception() {
            Some(e) => e
                .message()
                .map(|m| format!("SyntaxError: {m}"))
                .unwrap_or_else(|| e.to_string()),
            None => "SyntaxError".to_string(),
        })
    })
}

/// Validate JS syntax — stub when scripts feature is disabled.
#[cfg(not(feature = "scripts"))]
pub fn validate_syntax(_source: &str) -> Option<String> {
    Some("Script engine is not available (scripts feature disabled)".to_string())
}

/// Execute a script with the given input and resource limits.
#[cfg(feature = "scripts")]
pub fn execute_script(
    source: &str,
    input: &Value,
    cpu_limit_ms: u64,
    memory_limit_bytes: u64,
) -> ScriptResult {
    execute_script_with(source, input, cpu_limit_ms, memory_limit_bytes, None)
}

/// [`execute_script`] with the tag API (`tags`, `use`, `log`) when `host` is given.
#[cfg(feature = "scripts")]
pub fn execute_script_with(
    source: &str,
    input: &Value,
    cpu_limit_ms: u64,
    memory_limit_bytes: u64,
    host: Option<Arc<dyn TagHost>>,
) -> ScriptResult {
    let start = Instant::now();
    let input_json = input.to_string();
    let result = execute_with_timeout(source, &input_json, cpu_limit_ms, memory_limit_bytes, host);
    let duration_ms = start.elapsed().as_millis() as u64;
    match result {
        Ok(output) => ScriptResult {
            success: true,
            output: Some(output),
            error: None,
            duration_ms,
        },
        Err(e) => ScriptResult {
            success: false,
            output: None,
            error: Some(e),
            duration_ms,
        },
    }
}

/// Execute a script — stub when scripts feature is disabled.
#[cfg(not(feature = "scripts"))]
pub fn execute_script_with(
    source: &str,
    input: &Value,
    cpu_limit_ms: u64,
    memory_limit_bytes: u64,
    _host: Option<Arc<dyn TagHost>>,
) -> ScriptResult {
    execute_script(source, input, cpu_limit_ms, memory_limit_bytes)
}

/// Execute a script — stub when scripts feature is disabled.
#[cfg(not(feature = "scripts"))]
pub fn execute_script(
    _source: &str,
    _input: &Value,
    _cpu_limit_ms: u64,
    _memory_limit_bytes: u64,
) -> ScriptResult {
    ScriptResult {
        success: false,
        output: None,
        error: Some("Script engine is not available (scripts feature disabled)".to_string()),
        duration_ms: 0,
    }
}

#[cfg(feature = "scripts")]
fn execute_with_timeout(
    source: &str,
    input_json: &str,
    cpu_limit_ms: u64,
    memory_limit_bytes: u64,
    host: Option<Arc<dyn TagHost>>,
) -> Result<String, String> {
    // Security pattern blocking (unchanged from the boa backend).
    if let Some(why) = crate::tag_api::host::source_refusal(source) {
        return Err(why.to_string());
    }

    let (tx, rx) = std::sync::mpsc::channel();
    let source = source.to_string();
    let input_json = input_json.to_string();

    std::thread::spawn(move || {
        let result =
            run_script_in_quickjs(&source, &input_json, memory_limit_bytes, cpu_limit_ms, host);
        let _ = tx.send(result);
    });

    let timeout = Duration::from_millis(cpu_limit_ms);
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(format!(
            "Script execution timed out after {}ms",
            cpu_limit_ms
        )),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err("Script execution thread panicked".to_string())
        }
    }
}

/// Run a script on a fresh QuickJS runtime (worker thread).
///
/// Contract (preserved from the boa backend):
/// - `input` is a global holding the parsed JSON input.
/// - If `main` is defined, its return is the result; otherwise `undefined`.
/// - `undefined`/`null` result → output `"{}"`; otherwise JSON-stringified.
#[cfg(feature = "scripts")]
fn run_script_in_quickjs(
    source: &str,
    input_json: &str,
    memory_limit_bytes: u64,
    cpu_limit_ms: u64,
    host: Option<Arc<dyn TagHost>>,
) -> Result<String, String> {
    use rquickjs::{Context, Runtime};

    let runtime = Runtime::new().map_err(|e| format!("runtime init failed: {e}"))?;
    runtime.set_memory_limit(memory_limit_bytes as usize);
    runtime.set_max_stack_size(2 * 1024 * 1024);

    // Interrupt handler: abort (return true) once the deadline has passed.
    let deadline = Instant::now() + Duration::from_millis(cpu_limit_ms.max(1));
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));

    let ctx = Context::full(&runtime).map_err(|e| format!("context init failed: {e}"))?;

    ctx.with(|c| -> Result<String, String> {
        if let Some(host) = host {
            install_tag_api(&c, host).map_err(|e| format!("tag API init failed: {}", script_error(&c, e)))?;
        }
        // Build the full program: inject `input` via JSON.parse, run the user
        // source, then call `main(input)` if defined and JSON.stringify its result.
        let input_lit = js_string_literal(input_json);
        let program = format!(
            "(function () {{\n\
             \x20\x20\x20\x20var input = JSON.parse({input_lit});\n\
             \x20\x20\x20\x20{source}\n\
             \x20\x20\x20\x20var __r = (typeof main === 'function') ? main(input) : undefined;\n\
             \x20\x20\x20\x20return (__r === undefined || __r === null) ? '{{}}' : JSON.stringify(__r);\n\
             }})()",
            input_lit = input_lit,
            source = source
        );
        refuse_nul(&program)?;
        let out: String = c
            .eval::<String, _>(program.as_str())
            .map_err(|e| script_error(&c, e))?;
        Ok(out)
    })
}

/// The JavaScript side of the tag API: `tags`, `use` and `log` on top of the
/// host functions (`__vt_*`, JSON text in and out). docs/scripting.md.
#[cfg(feature = "scripts")]
const TAG_API_PRELUDE: &str = r#"
var __vt_dispatch;
var tags = (function () {
  function call(f, a) {
    var r = JSON.parse(f(a));
    if (r !== null && typeof r === 'object' && r.__error) throw new Error(r.__error);
    return r;
  }
  var subs = {};
  var api = {
    get: function (ref) { return call(__vt_get, String(ref)); },
    value: function (ref) { var t = api.get(ref); return t ? t.v : null; },
    find: function (query) { return call(__vt_find, JSON.stringify(query || {})); },
    instances: function (type) { return call(__vt_instances, type == null ? '' : String(type)); },
    write: function (ref, value, opts) {
      return call(__vt_write, JSON.stringify({ tag: String(ref), value: Number(value), reason: opts && opts.reason }));
    },
    subscribe: function (what, cb, opts) {
      if (typeof cb !== 'function') throw new Error('tags.subscribe(refsOrQuery, callback[, opts])');
      var spec = { opts: opts || {} };
      if (typeof what === 'string') spec.keys = [what];
      else if (Array.isArray(what)) spec.keys = what.map(String);
      else spec.query = what || {};
      var id = call(__vt_subscribe, JSON.stringify(spec));
      subs[id] = cb;
      return id;
    }
  };
  __vt_dispatch = function (json) {
    var items = JSON.parse(json);
    for (var i = 0; i < items.length; i++) {
      var it = items[i], cb = subs[it[0]];
      if (!cb) continue;
      try { cb(it[2].v, it[2], it[1]); } catch (e) { __vt_log('error in tags.subscribe callback for ' + it[1] + ': ' + e); }
    }
  };
  return api;
})();
function log() {
  __vt_log(Array.prototype.map.call(arguments, function (a) { return typeof a === 'string' ? a : JSON.stringify(a); }).join(' '));
}
var use = (function () {
  var loaded = {}, loading = {};
  return function use(name) {
    name = String(name);
    if (loaded[name]) return loaded[name].exports;
    if (loading[name]) throw new Error('use("' + name + '"): modules use each other in a circle');
    var src = JSON.parse(__vt_module(name));
    if (src !== null && typeof src === 'object' && src.__error) throw new Error(src.__error);
    loading[name] = true;
    var module = { exports: {} };
    try { (new Function('module', 'exports', 'tags', 'log', 'use', src))(module, module.exports, tags, log, use); }
    finally { delete loading[name]; }
    loaded[name] = module;
    return module.exports;
  };
})();
"#;

/// Put the host functions and the prelude into `c`.
#[cfg(feature = "scripts")]
fn install_tag_api(c: &rquickjs::Ctx<'_>, host: Arc<dyn TagHost>) -> rquickjs::Result<()> {
    use rquickjs::Function;
    let g = c.globals();
    let h = host.clone();
    g.set(
        "__vt_get",
        Function::new(c.clone(), move |k: String| h.get(&k).to_string())?,
    )?;
    let h = host.clone();
    g.set(
        "__vt_find",
        Function::new(c.clone(), move |q: String| h.find(&q).to_string())?,
    )?;
    let h = host.clone();
    g.set(
        "__vt_instances",
        Function::new(c.clone(), move |t: String| h.instances(&t).to_string())?,
    )?;
    let h = host.clone();
    g.set(
        "__vt_write",
        Function::new(c.clone(), move |r: String| h.write(&r).to_string())?,
    )?;
    let h = host.clone();
    g.set(
        "__vt_subscribe",
        Function::new(c.clone(), move |s: String| h.subscribe(&s).to_string())?,
    )?;
    let h = host.clone();
    g.set(
        "__vt_module",
        Function::new(c.clone(), move |n: String| h.module(&n).to_string())?,
    )?;
    let h = host;
    g.set(
        "__vt_log",
        Function::new(c.clone(), move |l: String| h.log(&l))?,
    )?;
    c.eval::<(), _>(TAG_API_PRELUDE)
}

/// A script that runs as a service: its top level ran once (registering its
/// subscriptions), and it stays loaded to run callbacks. Lives on its own
/// thread; see `crate::script_service`.
#[cfg(feature = "scripts")]
pub struct Service {
    pub tx: std::sync::mpsc::Sender<ServiceMsg>,
}

/// What a service thread is asked to do.
#[cfg(feature = "scripts")]
pub enum ServiceMsg {
    /// Run the callbacks of these changes: JSON `[[sub_id, key, {v,q,s,ts}], ...]`.
    Dispatch(String),
    Stop,
}

/// What a service thread reports.
#[derive(Debug)]
pub enum ServiceEvent {
    /// The top level ran (or failed).
    Started(Result<(), String>),
    /// A dispatch finished: how long the callbacks took, and their error.
    Done { micros: u64, error: Option<String> },
}

/// Start `source` as a service on a thread of its own, with the CPU limit per
/// run (top level, then each dispatch) and the memory limit for its lifetime.
#[cfg(feature = "scripts")]
pub fn start_service(
    source: String,
    cpu_limit_ms: i64,
    memory_limit_bytes: i64,
    host: Arc<dyn TagHost>,
    events: tokio::sync::mpsc::UnboundedSender<ServiceEvent>,
) -> Service {
    let (cpu, mem) = clamp_limits(cpu_limit_ms, memory_limit_bytes);
    let (tx, rx) = std::sync::mpsc::channel::<ServiceMsg>();
    std::thread::Builder::new()
        .name("voltrus-script".into())
        .spawn(move || service_thread(&source, cpu as u64, mem as u64, host, rx, events))
        .expect("spawn script thread");
    Service { tx }
}

#[cfg(feature = "scripts")]
fn service_thread(
    source: &str,
    cpu_limit_ms: u64,
    memory_limit_bytes: u64,
    host: Arc<dyn TagHost>,
    rx: std::sync::mpsc::Receiver<ServiceMsg>,
    events: tokio::sync::mpsc::UnboundedSender<ServiceEvent>,
) {
    use rquickjs::{Context, Function, Runtime};
    use std::sync::atomic::{AtomicU64, Ordering};
    if let Some(why) = crate::tag_api::host::source_refusal(source) {
        let _ = events.send(ServiceEvent::Started(Err(why.to_string())));
        return;
    }
    let started = Instant::now();
    // Milliseconds since `started` after which the running code is interrupted.
    let deadline = Arc::new(AtomicU64::new(0));
    let arm = |d: &AtomicU64| {
        d.store(
            started.elapsed().as_millis() as u64 + cpu_limit_ms.max(1),
            Ordering::Relaxed,
        )
    };
    let setup = || -> Result<(Runtime, Context), String> {
        let runtime = Runtime::new().map_err(|e| format!("runtime init failed: {e}"))?;
        runtime.set_memory_limit(memory_limit_bytes as usize);
        runtime.set_max_stack_size(2 * 1024 * 1024);
        let d = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            started.elapsed().as_millis() as u64 >= d.load(Ordering::Relaxed)
        })));
        let ctx = Context::full(&runtime).map_err(|e| format!("context init failed: {e}"))?;
        Ok((runtime, ctx))
    };
    let (_runtime, ctx) = match setup() {
        Ok(rc) => rc,
        Err(e) => {
            let _ = events.send(ServiceEvent::Started(Err(e)));
            return;
        }
    };
    arm(&deadline);
    let init = ctx.with(|c| -> Result<(), String> {
        install_tag_api(&c, host)
            .map_err(|e| format!("tag API init failed: {}", script_error(&c, e)))?;
        let program = format!("(function () {{\n{source}\n}})()");
        refuse_nul(&program)?;
        c.eval::<(), _>(program).map_err(|e| script_error(&c, e))
    });
    let ok = init.is_ok();
    let _ = events.send(ServiceEvent::Started(init));
    if !ok {
        return;
    }
    while let Ok(msg) = rx.recv() {
        match msg {
            ServiceMsg::Stop => break,
            ServiceMsg::Dispatch(json) => {
                let t = Instant::now();
                arm(&deadline);
                let error = ctx.with(|c| -> Option<String> {
                    let f: Function = c.globals().get("__vt_dispatch").ok()?;
                    f.call::<_, ()>((json,)).err().map(|e| script_error(&c, e))
                });
                let micros = t.elapsed().as_micros() as u64;
                if events.send(ServiceEvent::Done { micros, error }).is_err() {
                    break;
                }
            }
        }
    }
}

/// The message of a script exception.
#[cfg(feature = "scripts")]
fn script_error(c: &rquickjs::Ctx<'_>, e: rquickjs::Error) -> String {
    if let rquickjs::Error::Exception = e {
        let caught = c.catch();
        if let Some(ex) = caught.as_exception() {
            return format!(
                "Script error: {}",
                ex.message().unwrap_or_else(|| ex.to_string())
            );
        }
        return format!("Script error: {caught:?}");
    }
    format!("Script error: {e}")
}

/// Refuse a program with a NUL byte, with the message rquickjs 0.12 gave.
/// rquickjs 0.15 evaluates such a source instead of refusing it; keeping the
/// refusal keeps script behaviour as it was (`validate_syntax` refuses NUL too).
#[cfg(feature = "scripts")]
fn refuse_nul(program: &str) -> Result<(), String> {
    if !program.contains('\0') {
        return Ok(());
    }
    match std::ffi::CString::new(program) {
        Ok(_) => Ok(()),
        Err(e) => Err(format!("Script error: {}", rquickjs::Error::from(e))),
    }
}

/// Embed an arbitrary string as a double-quoted JS string literal.
#[cfg(feature = "scripts")]
fn js_string_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_validate_syntax_empty() {
        assert!(validate_syntax("").is_some());
        assert!(validate_syntax("   ").is_some());
    }

    #[test]
    fn test_execute_blocks_require() {
        let source = "function main() { require('fs'); }";
        let input = json!({});
        let result = execute_script(source, &input, 1000, 1048576);
        assert!(!result.success);
        assert!(result.error.unwrap().contains("require"));
    }

    #[test]
    fn test_execute_blocks_fetch() {
        let source = "function main() { fetch('http://evil.com'); }";
        let input = json!({});
        let result = execute_script(source, &input, 1000, 1048576);
        assert!(!result.success);
        assert!(result.error.unwrap().contains("network"));
    }

    #[test]
    fn test_execute_blocks_process() {
        let source = "function main() { process.exit(1); }";
        let input = json!({});
        let result = execute_script(source, &input, 1000, 1048576);
        assert!(!result.success);
        assert!(result.error.unwrap().contains("process"));
    }

    #[cfg(feature = "scripts")]
    #[test]
    fn test_validate_syntax_valid() {
        let source = "function main(input) { return { outputs: {} }; }";
        assert_eq!(validate_syntax(source), None);
    }

    #[cfg(feature = "scripts")]
    #[test]
    fn validate_syntax_compiles_without_running() {
        // Running this would never end; compiling it is instant.
        let started = Instant::now();
        assert_eq!(validate_syntax("while (true) {}"), None);
        assert!(started.elapsed() < Duration::from_secs(2));
        // A top-level throw is not a syntax error: nothing runs.
        assert_eq!(validate_syntax("throw new Error('x')"), None);
    }

    #[test]
    fn limits_are_clamped() {
        assert_eq!(clamp_limits(-1, -1), (1, 65_536));
        assert_eq!(clamp_limits(i64::MAX, i64::MAX), (10_000, 67_108_864));
        assert_eq!(clamp_limits(1000, 1_048_576), (1000, 1_048_576));
    }

    #[cfg(feature = "scripts")]
    #[test]
    fn test_validate_syntax_unbalanced_braces() {
        let source = "function main() { return 1; ";
        assert!(validate_syntax(source).is_some());
    }

    #[cfg(feature = "scripts")]
    #[test]
    fn test_execute_main_returns_output() {
        let source = "function main(input) { return { doubled: input.x * 2 }; }";
        let input = json!({ "x": 21 });
        let result = execute_script(source, &input, 1000, 1048576);
        assert!(result.success, "err: {:?}", result.error);
        let out: Value = serde_json::from_str(&result.output.unwrap()).unwrap();
        assert_eq!(out["doubled"], 42);
    }

    /// A host with two tags, a module and a log, recording writes.
    #[cfg(feature = "scripts")]
    #[derive(Default)]
    struct FakeHost {
        writes: std::sync::Mutex<Vec<String>>,
        logs: std::sync::Mutex<Vec<String>>,
        subscribe_ok: bool,
    }

    #[cfg(feature = "scripts")]
    impl TagHost for FakeHost {
        fn get(&self, key: &str) -> Value {
            match key {
                "p1_flow" => json!({"v": 12.5, "q": "good", "s": "normal", "ts": 1}),
                "p2_flow" => json!({"v": 7.5, "q": "good", "s": "normal", "ts": 1}),
                _ => Value::Null,
            }
        }
        fn find(&self, query: &str) -> Value {
            let q: Value = serde_json::from_str(query).unwrap();
            if q["type"] == "pump" {
                json!([{"key": "p1_flow", "instance": "P-1", "role": "flow"}, {"key": "p2_flow", "instance": "P-2", "role": "flow"}])
            } else {
                json!([])
            }
        }
        fn instances(&self, type_id: &str) -> Value {
            assert_eq!(type_id, "pump");
            json!([{"name": "P-1", "type": "pump", "tags": {"flow": "p1_flow", "kpi": "p1_kpi"}},
                   {"name": "P-2", "type": "pump", "tags": {"flow": "p2_flow", "kpi": "p2_kpi"}}])
        }
        fn write(&self, request: &str) -> Value {
            self.writes.lock().unwrap().push(request.to_string());
            json!({"status": "queued", "command": "c1"})
        }
        fn subscribe(&self, _spec: &str) -> Value {
            if self.subscribe_ok {
                json!(1)
            } else {
                crate::tag_api::host::host_error("tags.subscribe works in service scripts")
            }
        }
        fn module(&self, name: &str) -> Value {
            match name {
                "utils" => json!(
                    "exports.double = function (x) { return 2 * x; }; exports.again = use('more').three;"
                ),
                "more" => json!("module.exports = { three: 3 };"),
                "loop_a" => json!("use('loop_b');"),
                "loop_b" => json!("use('loop_a');"),
                _ => crate::tag_api::host::host_error(format!(
                    "use(\"{name}\"): no script of that name"
                )),
            }
        }
        fn log(&self, line: &str) {
            self.logs.lock().unwrap().push(line.to_string());
        }
    }

    #[cfg(feature = "scripts")]
    fn run_with(source: &str, host: &Arc<FakeHost>) -> ScriptResult {
        let h: Arc<dyn TagHost> = host.clone();
        execute_script_with(source, &json!({}), 2000, 4 * 1024 * 1024, Some(h))
    }

    #[cfg(feature = "scripts")]
    #[test]
    fn tag_api_reads_finds_and_writes() {
        let host = Arc::new(FakeHost::default());
        let r = run_with(
            "function main() {\n\
               var t = tags.get('p1_flow');\n\
               var found = tags.find({type: 'pump'});\n\
               var res = tags.write('p1_setpoint', t.v * 2, {reason: 'test'});\n\
               log('wrote', res.status);\n\
               return {v: t.v, value: tags.value('p2_flow'), n: found.length, missing: tags.get('nope'), status: res.status};\n\
             }",
            &host,
        );
        assert!(r.success, "{:?}", r.error);
        let out: Value = serde_json::from_str(&r.output.unwrap()).unwrap();
        assert_eq!(
            out,
            json!({"v": 12.5, "value": 7.5, "n": 2, "missing": null, "status": "queued"})
        );
        let w: Value = serde_json::from_str(&host.writes.lock().unwrap()[0]).unwrap();
        assert_eq!(
            (w["tag"].as_str(), w["value"].as_f64(), w["reason"].as_str()),
            (Some("p1_setpoint"), Some(25.0), Some("test"))
        );
        assert_eq!(host.logs.lock().unwrap()[0], "wrote queued");
    }

    /// The KPI example of docs/scripting.md: every instance of a type.
    #[cfg(feature = "scripts")]
    #[test]
    fn kpi_for_every_instance_of_a_type() {
        let host = Arc::new(FakeHost::default());
        let r = run_with(
            "var u = use('utils');\n\
             tags.instances('pump').forEach(function (p) {\n\
               tags.write(p.tags.kpi, u.double(tags.value(p.tags.flow)) + u.again);\n\
             });",
            &host,
        );
        assert!(r.success, "{:?}", r.error);
        let writes: Vec<Value> = host
            .writes
            .lock()
            .unwrap()
            .iter()
            .map(|w| serde_json::from_str(w).unwrap())
            .collect();
        assert_eq!(writes[0]["tag"], "p1_kpi");
        assert_eq!(writes[0]["value"], 28.0);
        assert_eq!(writes[1]["tag"], "p2_kpi");
        assert_eq!(writes[1]["value"], 18.0);
    }

    #[cfg(feature = "scripts")]
    #[test]
    fn modules_fail_cleanly() {
        let host = Arc::new(FakeHost::default());
        let r = run_with("use('loop_a');", &host);
        let e = r.error.unwrap();
        assert!(e.contains("circle"), "{e}");
        let r = run_with("use('nope');", &host);
        assert!(r.error.unwrap().contains("no script of that name"));
        let r = run_with("tags.subscribe('p1_flow', function () {});", &host);
        assert!(r.error.unwrap().contains("service scripts"));
    }

    /// A NUL byte in the source is refused before it reaches QuickJS, with the
    /// message rquickjs 0.12 gave (0.15 would evaluate it).
    #[cfg(feature = "scripts")]
    #[tokio::test]
    async fn a_nul_byte_in_the_source_is_refused() {
        let r = execute_script("var x = 1;\0", &json!({}), 1000, 1048576);
        let e = r.error.unwrap();
        assert!(!r.success);
        assert!(
            e.starts_with("Script error: String contained internal null bytes: "),
            "{e}"
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _svc = start_service(
            "var x = 1;\0".into(),
            50,
            4 * 1024 * 1024,
            Arc::new(FakeHost::default()),
            tx,
        );
        match rx.recv().await {
            Some(ServiceEvent::Started(Err(e))) => assert!(
                e.starts_with("Script error: String contained internal null bytes: "),
                "{e}"
            ),
            _ => panic!("the service should not start"),
        }
    }

    /// The examples of docs/scripting.md compile and pass the sandbox rules.
    #[cfg(feature = "scripts")]
    #[test]
    fn examples_compile() {
        for src in [
            include_str!("../examples/scripts/pump-specific-energy.js"),
            include_str!("../examples/scripts/utils.js"),
        ] {
            assert_eq!(validate_syntax(src), None);
            assert_eq!(crate::tag_api::host::source_refusal(src), None);
        }
    }

    #[cfg(feature = "scripts")]
    #[test]
    fn without_a_host_there_is_no_tag_api() {
        let r = execute_script(
            "function main() { return {t: typeof tags}; }",
            &json!({}),
            1000,
            1048576,
        );
        assert_eq!(r.output.unwrap(), r#"{"t":"undefined"}"#);
    }

    #[cfg(feature = "scripts")]
    #[tokio::test]
    async fn a_service_runs_callbacks_per_change_within_its_cpu_limit() {
        let host = Arc::new(FakeHost {
            subscribe_ok: true,
            ..Default::default()
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let svc = start_service(
            "var n = 0;\n\
             tags.subscribe(['p1_flow'], function (v, info, key) {\n\
               n++;\n\
               if (v < 0) { while (true) {} }\n\
               tags.write('out', v + n);\n\
             });"
            .into(),
            50,
            4 * 1024 * 1024,
            host.clone(),
            tx,
        );
        assert!(matches!(
            rx.recv().await,
            Some(ServiceEvent::Started(Ok(())))
        ));
        svc.tx
            .send(ServiceMsg::Dispatch(
                r#"[[1,"p1_flow",{"v":10,"q":"good","s":"normal"}]]"#.into(),
            ))
            .unwrap();
        assert!(matches!(
            rx.recv().await,
            Some(ServiceEvent::Done { error: None, .. })
        ));
        // A callback that never ends is stopped at the CPU limit...
        svc.tx
            .send(ServiceMsg::Dispatch(r#"[[1,"p1_flow",{"v":-1}]]"#.into()))
            .unwrap();
        match rx.recv().await {
            Some(ServiceEvent::Done {
                error: Some(e),
                micros,
            }) => {
                assert!(micros < 2_000_000, "{micros}");
                assert!(e.contains("interrupted"), "{e}");
            }
            other => panic!("{other:?}"),
        }
        // ...and the service keeps running.
        svc.tx
            .send(ServiceMsg::Dispatch(r#"[[1,"p1_flow",{"v":20}]]"#.into()))
            .unwrap();
        assert!(matches!(
            rx.recv().await,
            Some(ServiceEvent::Done { error: None, .. })
        ));
        let writes = host.writes.lock().unwrap().clone();
        assert_eq!(writes.len(), 2);
        assert!(writes[1].contains("\"value\":23"), "{writes:?}");
        svc.tx.send(ServiceMsg::Stop).unwrap();
    }

    #[cfg(feature = "scripts")]
    #[test]
    fn test_execute_no_main_returns_empty() {
        let source = "var x = 1 + 1;";
        let input = json!({});
        let result = execute_script(source, &input, 1000, 1048576);
        assert!(result.success);
        assert_eq!(result.output.unwrap(), "{}");
    }
}
