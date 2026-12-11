#!/usr/bin/env node
// One live client (docs/custom-web-ui.md) that measures what a custom page receives.
//   node client.mjs --base http://127.0.0.1:3000 --user bench --password pw [--deadband 0.5]
//        [--min-interval-ms 0] [--warmup 10] [--window 60] [--latency-tag send_time]
// Signs in, takes a page token, subscribes to every tag, and after --warmup seconds counts --window
// seconds: frames, bytes and values per second, and latency per value (arrival minus the value's
// read time `ts`; for --latency-tag, arrival minus its value, the simulator's send time in Unix ms).
// Prints one JSON line.
const arg = (k, d) => { const i = process.argv.indexOf('--' + k); return i > 0 ? process.argv[i + 1] : d; };
const base = arg('base'), user = arg('user'), password = arg('password');
const deadband = arg('deadband') ? +arg('deadband') : undefined;
const minInterval = arg('min-interval-ms') ? +arg('min-interval-ms') : undefined;
const warmup = +arg('warmup', 10), window = +arg('window', 60), latencyTag = arg('latency-tag', 'send_time');

const login = await fetch(base + '/api/v1/auth/login', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ username: user, password }) });
if (!login.ok) throw new Error('sign-in failed: ' + login.status + ' ' + await login.text());
const cookie = login.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ');
const tok = await fetch(base + '/api/v1/live/token', { method: 'POST', headers: { cookie } });
if (!tok.ok) throw new Error('token refused: ' + tok.status + ' ' + await tok.text());
const { token } = await tok.json();
const sources = await (await fetch(base + '/api/v1/data-sources', { headers: { cookie } })).json();
const tags = [...new Set((Array.isArray(sources) ? sources : sources.data_sources || []).map((s) => s.key))];

const ws = new WebSocket(base.replace(/^http/, 'ws') + '/api/v1/live/ws');
let measuring = false, frames = 0, bytes = 0, values = 0, updates = 0;
const lat = [], sendLat = [];
let snapshotAt = 0;
ws.onopen = () => ws.send(JSON.stringify({ type: 'hello', token, version: 1 }));
ws.onmessage = (ev) => {
  const now = Date.now();
  const m = JSON.parse(ev.data);
  if (m.type === 'welcome') {
    ws.send(JSON.stringify({ type: 'subscribe', id: 'all', tags, deadband, min_interval_ms: minInterval }));
    setInterval(() => ws.send('{"type":"ping"}'), 20000);
    return;
  }
  if (m.type === 'snapshot') { snapshotAt = now; return; }
  if (!measuring) return;
  frames++; bytes += Buffer.byteLength(ev.data);
  if (m.type !== 'update') return;
  updates++;
  for (const [tag, v] of Object.entries(m.values)) {
    values++;
    if (tag === latencyTag && v.v != null) sendLat.push(now - v.v);
    else if (v.ts) lat.push(now - v.ts);
  }
};
ws.onerror = (e) => { console.error('ws error', e.message); process.exit(1); };
await new Promise((r) => setTimeout(r, warmup * 1000));
measuring = true;
const t0 = Date.now();
await new Promise((r) => setTimeout(r, window * 1000));
measuring = false;
const secs = (Date.now() - t0) / 1000;
const pct = (xs, p) => { if (!xs.length) return null; const s = xs.slice().sort((a, b) => a - b); return s[Math.min(s.length - 1, Math.floor((p / 100) * s.length))]; };
console.log(JSON.stringify({
  tags: tags.length, deadband: deadband ?? 0, min_interval_ms: minInterval ?? 0, window_s: +secs.toFixed(1),
  frames_per_s: +(frames / secs).toFixed(1), update_msgs_per_s: +(updates / secs).toFixed(1),
  values_per_s: +(values / secs).toFixed(1), bytes_per_s: Math.round(bytes / secs),
  latency_ms: { p50: pct(lat, 50), p95: pct(lat, 95), p99: pct(lat, 99), n: lat.length },
  send_time_latency_ms: { p50: pct(sendLat, 50), p95: pct(sendLat, 95), n: sendLat.length },
  snapshot_received: !!snapshotAt,
}));
ws.close();
process.exit(0);
