// voltrus-live.js: live tags, alarms and writes for custom Voltrus SCADA pages.
// One ES module, no bundler: <script type="module"> import { connect } from '/custom/voltrus-live.js'
// Protocol and examples: docs/custom-web-ui.md. MIT License (sdks/LICENSE).

const PROTOCOL = 1;

export function connect(options = {}) {
  const base = options.base || location.origin;
  const wsUrl = options.url || base.replace(/^http/, 'ws') + '/api/v1/live/ws';
  const tokenUrl = options.tokenUrl || base + '/api/v1/live/token';
  const onStatus = options.onStatus || (() => {});
  const onError = options.onError || ((e) => console.warn('voltrus-live:', e.code, e.message));

  const groups = new Map(); // subscription id -> { opts, tags: Map<tag, Set<cb>> }
  const alarmCbs = new Set();
  const writes = new Map(); // req -> { resolve, reject, timer }
  const last = new Map(); // tag -> latest { v, q, s, ts, unit, name, decimals, min, max }
  const meta = new Map(); // tag -> { unit, name, decimals, min, max }
  let alarms = new Map();
  let ws = null, info = null, closed = false, retry = 0, seq = 0;
  let watchdog = 0, pinger = 0, flushQueued = false, retryTimer = 0;

  async function getToken() {
    if (options.getToken) return options.getToken();
    const q = options.readOnly ? '?read_only=true' : '';
    const r = await fetch(tokenUrl + q, { method: 'POST', credentials: 'include' });
    const body = await r.json().catch(() => ({}));
    if (!r.ok) throw Object.assign(new Error(body.error || r.statusText), { code: body.code || 'unauthorized', status: r.status });
    return body.token;
  }

  function status(s, detail) { onStatus(s, detail); }

  async function open() {
    if (closed) return;
    status('connecting');
    let token;
    try {
      token = await getToken();
    } catch (e) {
      if (e.status === 401 || e.status === 403) { status('signed_out', e); return; }
      return later();
    }
    if (closed) return;
    const sock = (ws = new WebSocket(wsUrl));
    sock.onopen = () => sock.send(JSON.stringify({ type: 'hello', token, version: PROTOCOL }));
    sock.onmessage = (ev) => { if (sock === ws) receive(JSON.parse(ev.data)); };
    sock.onclose = () => {
      if (sock !== ws) return;
      clearInterval(pinger); clearTimeout(watchdog);
      ws = null; info = null;
      for (const [, w] of writes) { clearTimeout(w.timer); w.reject(Object.assign(new Error('disconnected'), { code: 'disconnected' })); }
      writes.clear();
      if (!closed) { status('closed'); later(); }
    };
  }

  function later() {
    const delay = Math.min(10000, 500 * 2 ** retry++) * (0.75 + Math.random() / 2);
    clearTimeout(retryTimer);
    retryTimer = setTimeout(open, delay);
  }

  function send(msg) { if (ws && ws.readyState === 1 && info) ws.send(JSON.stringify(msg)); }

  function alive() {
    clearTimeout(watchdog);
    // Three missed heartbeats: the connection is dead even if the socket says otherwise.
    watchdog = setTimeout(() => ws && ws.close(), (info ? info.heartbeat_ms : 5000) * 3);
  }

  function receive(m) {
    alive();
    switch (m.type) {
      case 'welcome':
        info = m; retry = 0;
        pinger = setInterval(() => send({ type: 'ping' }), 20000);
        status('open', m);
        for (const id of groups.keys()) subscribe(id);
        if (alarmCbs.size) send({ type: 'subscribe_alarms', id: 'alarms' });
        break;
      case 'snapshot':
        for (const [tag, m2] of Object.entries(m.meta || {})) meta.set(tag, m2);
      // falls through
      case 'update':
        for (const [tag, val] of Object.entries(m.values)) deliver(m.id, tag, val);
        break;
      case 'alarms':
        alarms = new Map(m.active.map((a) => [a.id, a]));
        for (const cb of alarmCbs) cb([...alarms.values()], null);
        break;
      case 'alarm': {
        const a = Object.assign(alarms.get(m.alarm.id) || {}, m.alarm);
        if (a.state === 'resolved') alarms.delete(a.id); else alarms.set(a.id, a);
        for (const cb of alarmCbs) cb([...alarms.values()], m);
        break;
      }
      case 'values':
      case 'found':
      case 'ack_result':
      case 'write_result': {
        const w = writes.get(m.req);
        if (!w) break;
        writes.delete(m.req); clearTimeout(w.timer);
        if (m.type === 'values' || m.type === 'found' || m.ok || m.status === 'acked' || m.status === 'queued') w.resolve(m);
        else w.reject(Object.assign(new Error(m.message || m.status), m));
        break;
      }
      case 'error':
        if (m.code === 'unauthorized') status('signed_out', m);
        onError(m);
        break;
    }
  }

  function deliver(id, tag, v) {
    const val = Object.assign({}, meta.get(tag), v);
    last.set(tag, val);
    const g = groups.get(id);
    const cbs = g && (g.query ? g.cbs : g.tags.get(tag));
    if (cbs) for (const cb of cbs) cb(val.v, val, tag);
  }

  function subscribe(id) {
    const g = groups.get(id);
    const what = g.query ? { query: g.query } : { tags: [...g.tags.keys()] };
    send(Object.assign({ type: 'subscribe', id, deadband: g.opts.deadband, min_interval_ms: g.opts.minIntervalMs }, what));
  }

  // Subscriptions made in one go are sent as one message.
  function queueFlush(id) {
    groups.get(id).dirty = true;
    if (flushQueued) return;
    flushQueued = true;
    queueMicrotask(() => {
      flushQueued = false;
      for (const [gid, g] of groups) if (g.dirty) { g.dirty = false; subscribe(gid); }
    });
  }

  function request(msg, timeoutMs, read) {
    return new Promise((resolve, reject) => {
      if (!info) return reject(Object.assign(new Error('not connected'), { code: 'disconnected' }));
      if (!read && !info.can_write) return reject(Object.assign(new Error('read only'), { code: 'read_only' }));
      const req = 'r' + ++seq;
      const timer = setTimeout(() => { writes.delete(req); reject(Object.assign(new Error('no answer'), { code: 'timeout' })); }, timeoutMs || 30000);
      writes.set(req, { resolve, reject, timer });
      send(Object.assign({ req }, msg));
    });
  }

  const api = {
    /** Call `cb(value, {v, q, s, ts, unit, name, decimals}, tag)` now (if known) and on every change. Returns an unsubscribe function. */
    tag(tag, cb, opts = {}) {
      const id = 'g:' + (opts.deadband || 0) + ':' + (opts.minIntervalMs || 0);
      if (!groups.has(id)) groups.set(id, { opts, tags: new Map() });
      const g = groups.get(id);
      if (!g.tags.has(tag)) { g.tags.set(tag, new Set()); queueFlush(id); }
      g.tags.get(tag).add(cb);
      if (last.has(tag)) cb(last.get(tag).v, last.get(tag), tag);
      return () => {
        const cbs = g.tags.get(tag);
        if (!cbs) return;
        cbs.delete(cb);
        if (!cbs.size) { g.tags.delete(tag); queueFlush(id); }
      };
    },
    /** Like `tags.subscribe` in scripts: a key, keys or a query (`{type: 'pump', role: 'run'}`). */
    subscribe(what, cb, opts = {}) {
      if (typeof what === 'string') return api.tag(what, cb, opts);
      if (Array.isArray(what)) return api.tags(what, cb, opts);
      const id = 'q' + ++seq;
      groups.set(id, { opts, tags: new Map(), query: what, cbs: new Set([cb]) });
      queueFlush(id);
      return () => { groups.delete(id); send({ type: 'unsubscribe', id }); };
    },
    /** Latest values `{key: {v, q, s, ts}}` once, like `tags.get`. */
    get: (keys) => request({ type: 'get', tags: [].concat(keys) }, 0, true).then((m) => m.values),
    /** Tags matching a query, like `tags.find`. */
    find: (query) => request({ type: 'find', query: query || {} }, 0, true).then((m) => m.tags),
    /** Several tags, one callback `cb(value, info, tag)`. */
    tags(list, cb, opts) {
      const offs = list.map((t) => api.tag(t, cb, opts));
      return () => offs.forEach((off) => off());
    },
    /** `cb(openAlarms, event)`: the open alarms now, and after every change. */
    alarms(cb) {
      alarmCbs.add(cb);
      if (alarmCbs.size === 1) send({ type: 'subscribe_alarms', id: 'alarms' });
      else cb([...alarms.values()], null);
      return () => { alarmCbs.delete(cb); if (!alarmCbs.size) send({ type: 'unsubscribe', id: 'alarms' }); };
    },
    /** Write a tag. Resolves with the result (`acked`, or `queued` when the device has not answered yet). */
    write(tag, value, opts = {}) {
      return request({ type: 'write', tag, value, reason: opts.reason }, opts.timeoutMs);
    },
    /** Acknowledge an alarm by id (same rights as a write). */
    ackAlarm(id) {
      return request({ type: 'ack_alarm', alarm: id });
    },
    /** The latest `{v, q, s, ts}` of a tag, if any. */
    value: (tag) => last.get(tag),
    /** `{user, role, can_write, ...}` once connected, else null. */
    get info() { return info; },
    /** Connect again now (after signing in, for instance). */
    reconnect() { retry = 0; clearTimeout(retryTimer); if (ws) ws.close(); else open(); },
    close() { closed = true; clearTimeout(retryTimer); if (ws) ws.close(); },
  };
  open();
  return api;
}
