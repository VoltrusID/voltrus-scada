// voltrus-components.js: the fixed component set of custom Voltrus SCADA pages.
// <script type="module" src="/custom/voltrus-components.js"></script>, then place elements:
//   <vt-pump tag="p101a_run" alarm="p101a_fault" label="P-101A"></vt-pump>
// Page authors (people or AI) pick, place and bind components; they never draw symbols or colours.
// The look is fixed: an ISA-101 light/mid grey plant (dark theme optional), colour only for abnormal
// states, the HMI's alarm colours, no glow, gradients or shadows, every value with its unit, Plus Jakarta Sans.
// docs/custom-web-ui.md#components. MIT License (sdks/LICENSE).

import { connect } from './voltrus-live.js';

// The palettes, one place. Light (default): the ISA-101 light/mid grey plant with dark text; dark: the
// same rules on the dark HMI stage. Colour is only for abnormal states. A page picks the dark one with
// <html data-vt-theme="dark"> (or <meta name="vt-theme" content="dark">); nothing else is configurable.
const PALETTES = {
  light: {
    stage: '#d3d6da', panel: '#e0e3e6', rule: '#b9bec4', line: '#3d434b', on: '#4a5059', off: '#eef0f2',
    level: '#9aa2ac', band: '#cfd4d9', text: '#1b1f24', muted: '#545b64', stale: '#9b2aaa',
    1: ['#c81e1e', '#ffffff'], 2: ['#e2700f', '#111111'], 3: ['#e0b400', '#111111'],
  },
  dark: {
    stage: '#15181d', panel: '#1b1f25', rule: '#2c323b', line: '#b4bcc6', on: '#c9d0d8', off: '#1d2128',
    level: '#4a5361', band: '#252a32', text: '#e8edf2', muted: '#8b949e', stale: '#d65ce8',
    1: ['#f04646', '#ffffff'], 2: ['#f5821f', '#111111'], 3: ['#f2d22e', '#111111'],
  },
};
const THEME = (document.documentElement.dataset.vtTheme || document.querySelector('meta[name="vt-theme"]')?.content) === 'dark' ? 'dark' : 'light';
const C = PALETTES[THEME];
// The page's own layout CSS can follow the theme: var(--vt-stage), --vt-panel, --vt-text, --vt-muted, --vt-rule.
for (const k of ['stage', 'panel', 'text', 'muted', 'rule']) document.documentElement.style.setProperty(`--vt-${k}`, C[k]);
const FONT = "'Plus Jakarta Sans', system-ui, sans-serif";

if (!document.querySelector('link[data-vt-font]')) {
  const l = Object.assign(document.createElement('link'), { rel: 'stylesheet', href: 'https://fonts.googleapis.com/css2?family=Plus+Jakarta+Sans:wght@400;500;600;700&display=swap' });
  l.dataset.vtFont = '';
  document.head.append(l);
}

let shared = null;
/** The page's one live connection (voltrus-live.js), shared by every component. */
export function live() { return shared || (shared = connect({ onStatus: (s, d) => emit('status', [s, d]) })); }

const listeners = { status: new Set(), alarms: new Set() };
/** Tags bound by the components on this page: the default scope of <vt-alarms>. */
const pageTags = new Set();
let lastStatus = ['connecting'], openAlarms = [];
function emit(kind, args) {
  if (kind === 'status') lastStatus = args;
  for (const fn of listeners[kind]) fn(...args);
}
let alarmsBound = false;
function onAlarms(fn) {
  listeners.alarms.add(fn);
  if (!alarmsBound) { alarmsBound = true; live().alarms((list) => { openAlarms = list; emit('alarms', [list]); }); }
  fn(openAlarms);
  return () => listeners.alarms.delete(fn);
}
function onStatus(fn) { listeners.status.add(fn); live(); fn(...lastStatus); return () => listeners.status.delete(fn); }

const PRIORITY = { critical: 1, high: 1, warning: 2, medium: 2 };
const priorityOf = (a) => PRIORITY[a.priority] || PRIORITY[a.severity] || 3;
const unacked = (a) => a.state === 'active';
const isStale = (i) => !i || i.v == null || i.s === 'offline' || /^bad|stale/.test(i.q || '');
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
function fmt(i, decimals, unit) {
  const d = decimals ?? i?.decimals ?? 1;
  const u = unit ?? i?.unit ?? '';
  const n = i && i.v != null ? Number(i.v).toLocaleString(undefined, { minimumFractionDigits: d, maximumFractionDigits: d }) : '—';
  return `${n}${u ? `<span class="u">${esc(u)}</span>` : ''}`;
}

const sheet = new CSSStyleSheet();
sheet.replaceSync(`
:host { all: initial; display: inline-block; font-family: ${FONT}; color: ${C.text}; font-size: 13px; line-height: 1.35; }
* { box-sizing: border-box; font-family: ${FONT}; }
:host > * { color: ${C.text}; font-size: 13px; line-height: 1.35; font-style: normal; text-transform: none; letter-spacing: normal; }
.blink { animation: vt-blink 1s steps(1, end) infinite; }
@keyframes vt-blink { 50% { opacity: 0.15; } }
.eq { display: grid; justify-items: center; gap: 4px; width: var(--w); }
.eq svg { width: 100%; height: auto; overflow: visible; }
.name { font-weight: 600; letter-spacing: 0.02em; }
.state { color: ${C.muted}; font-size: 12px; }
.state.stale { color: ${C.stale}; }
.v { font-variant-numeric: tabular-nums; font-weight: 600; }
.u { color: ${C.muted}; font-weight: 500; margin-left: 3px; font-size: 0.85em; }
.card { background: ${C.panel}; border: 1px solid ${C.rule}; border-radius: 6px; padding: 10px 12px; min-width: 150px; }
.card .label { color: ${C.muted}; font-size: 12px; }
.card .v { font-size: 22px; }
.card.stale .v { color: ${C.muted}; text-decoration: line-through dashed ${C.stale}; }
.card.stale { border-style: dashed; border-color: ${C.stale}; }
.badge { display: inline-flex; align-items: center; justify-content: center; width: 18px; height: 18px; font-size: 11px; font-weight: 700; }
button { font: inherit; font-weight: 600; color: ${C.text}; background: ${C.off}; border: 1px solid ${C.line}; border-radius: 4px; padding: 6px 12px; cursor: pointer; }
button:disabled { color: ${C.muted}; border-color: ${C.rule}; cursor: not-allowed; }
button:focus-visible, input:focus-visible { outline: 2px solid ${C.on}; outline-offset: 2px; }
input { font: inherit; color: ${C.text}; background: ${C.off}; border: 1px solid ${C.rule}; border-radius: 4px; padding: 5px 8px; }
table { border-collapse: collapse; width: 100%; }
td, th { text-align: left; padding: 6px 8px; border-bottom: 1px solid ${C.rule}; font-size: 12px; vertical-align: middle; }
th { color: ${C.muted}; font-weight: 500; }
.muted { color: ${C.muted}; }
`);

// The ISA-101 priority mark: square 1, triangle 2, diamond 3.
function badgeSvg(p, x, y, blink) {
  const [fill, text] = C[p];
  const shape = p === 1 ? `<rect x="${x - 9}" y="${y - 9}" width="18" height="18" fill="${fill}"/>`
    : p === 2 ? `<path d="M${x} ${y - 11} L${x + 11} ${y + 9} L${x - 11} ${y + 9} Z" fill="${fill}"/>`
      : `<path d="M${x} ${y - 11} L${x + 11} ${y} L${x} ${y + 11} L${x - 11} ${y} Z" fill="${fill}"/>`;
  return `<g class="${blink ? 'blink' : ''}">${shape}<text x="${x}" y="${y + 4}" text-anchor="middle" font-size="11" font-weight="700" fill="${text}" font-family="${FONT}">${p}</text></g>`;
}
const badgeHtml = (p, blink) => `<svg class="badge" viewBox="0 0 26 26" width="18" height="18">${badgeSvg(p, 13, 13, blink)}</svg>`;

class VtBase extends HTMLElement {
  static get observedAttributes() { return ['tag', 'alarm', 'level', 'value', 'label', 'unit', 'decimals', 'max', 'min', 'function', 'loop', 'minutes', 'mode', 'size', 'scope', 'path', 'device', 'type', 'instance', 'tags', 'query']; }
  constructor() { super(); this.root = this.attachShadow({ mode: 'closed' }); this.root.adoptedStyleSheets = [sheet]; this.vals = {}; this.offs = []; }
  connectedCallback() { this.bind(); }
  disconnectedCallback() { this.offs.forEach((f) => f()); this.offs = []; }
  attributeChangedCallback() { if (this.isConnected) { this.disconnectedCallback(); this.bind(); } }
  /** Attribute names that hold tag names. */
  get tagAttrs() { return ['tag', 'alarm', 'level', 'value']; }
  bind() {
    for (const a of this.tagAttrs) {
      const t = this.getAttribute(a);
      if (t) pageTags.add(t);
      if (t) this.offs.push(live().tag(t, (_, info) => { this.vals[a] = info; this.render(); }));
    }
    this.offs.push(onAlarms((list) => { this.alarms = list; this.render(); }));
    this.render();
  }
  /** The worst open alarm on this component's tags: {p, unack} or null. */
  alarm() {
    const tags = this.tagAttrs.map((a) => this.getAttribute(a)).filter(Boolean);
    const mine = (this.alarms || []).filter((a) => tags.includes(a.tag));
    if (mine.length) {
      const p = Math.min(...mine.map(priorityOf));
      return { p, unack: mine.some((a) => priorityOf(a) === p && unacked(a)) };
    }
    // A fault bit with no alarm configured on it still counts, unacknowledged.
    const f = this.vals.alarm;
    return f && f.v ? { p: 1, unack: true } : null;
  }
}

// Equipment symbols: layers in a viewBox, painted by state. Paths of pump, tank, valve, compressor and
// instrument are the HMI's ISA-101 symbols (symbols/isa_*.json).
const SYMBOLS = {
  pump: { vb: [100, 100], w: 84, words: ['Running', 'Stopped'], layers: [
    ['M50 20 H90 V32 H74', 'line'], ['M4 50 H20', 'line'], ['M32 76 L24 92 H76 L68 76', 'line'],
    ['M20 50 A30 30 0 1 0 80 50 A30 30 0 1 0 20 50 Z', 'body']] },
  tank: { vb: [100, 160], w: 88, words: null, level: [7, 16, 86, 134], layers: [
    ['M6 26 Q6 16 16 16 L84 16 Q94 16 94 26 L94 150 L6 150 Z', 'shell'],
    ['M86 150 L94 150 M86 116.5 L94 116.5 M86 83 L94 83 M86 49.5 L94 49.5 M86 16 L94 16', 'detail']] },
  valve: { vb: [100, 70], w: 76, words: ['Open', 'Closed'], layers: [
    ['M8 25 L50 45 L8 65 Z M92 25 L50 45 L92 65 Z', 'body'], ['M50 45 L50 14', 'line'], ['M38 12 L62 12', 'line']] },
  compressor: { vb: [100, 100], w: 84, words: ['Running', 'Stopped'], layers: [
    ['M4 50 H20', 'line'], ['M80 50 H96', 'line'], ['M20 18 L80 36 V64 L20 82 Z', 'body']] },
  chiller: { vb: [100, 100], w: 88, words: ['Running', 'Stopped'], layers: [
    ['M4 34 H14 M4 66 H14 M86 34 H96 M86 66 H96', 'line'], ['M14 22 H86 V78 H14 Z', 'body'],
    ['M24 50 L32 38 L40 62 L48 38 L56 62 L64 38 L72 62 L76 50', 'inner']] },
  incomer: { vb: [100, 110], w: 84, words: ['Closed', 'Open'], layers: [
    ['M50 4 V32 M50 60 V88', 'line'], ['M36 32 H64 V60 H36 Z', 'body'], ['M6 92 H94', 'bus']] },
  ups: { vb: [100, 100], w: 84, words: ['Online', 'Off'], layers: [
    ['M4 50 H16 M84 50 H96', 'line'], ['M16 18 H84 V82 H16 Z', 'body'],
    ['M16 82 L84 18', 'inner'], ['M24 38 Q30 28 36 38 T48 38', 'inner'], ['M54 64 H74 M54 70 H58 M62 70 H66 M70 70 H74', 'inner']] },
  pv: { vb: [100, 92], w: 92, words: ['Producing', 'Off'], layers: [
    ['M45 62 V82 M30 82 H60', 'line'], ['M18 10 H92 L82 62 H8 Z', 'body'], ['M14 36 H87 M43 10 L36 62 M68 10 L60 62', 'inner']] },
  instrument: { vb: [80, 80], w: 64, words: null, layers: [['M11 40 A29 29 0 1 0 69 40 A29 29 0 1 0 11 40 Z', 'shell'], ['M11 40 H69', 'detail']] },
};

class VtEquipment extends VtBase {
  get kind() { return this.localName.slice(3); }
  render() {
    const sym = SYMBOLS[this.kind];
    const tag = this.getAttribute('tag'), lvl = this.getAttribute('level'), val = this.getAttribute('value');
    const main = this.vals[lvl ? 'level' : tag ? 'tag' : 'value'];
    const stale = [tag && 'tag', lvl && 'level', val && 'value'].filter(Boolean).some((a) => isStale(this.vals[a]));
    const running = !!(this.vals.tag && this.vals.tag.v);
    const al = this.alarm();
    const stroke = stale ? C.stale : al ? C[al.p][0] : C.line;
    const sw = al ? 2.5 : 1.75, dash = stale ? ' stroke-dasharray="4 3"' : '';
    const paint = (d, p) => {
      if (p === 'body') return `<path d="${d}" fill="${running && !stale ? C.on : C.off}" stroke="${stroke}" stroke-width="${sw}"${dash}/>`;
      if (p === 'shell') return `<path d="${d}" fill="${C.off}" stroke="${stroke}" stroke-width="${sw}"${dash}/>`;
      if (p === 'inner') return `<path d="${d}" fill="none" stroke="${running && !stale ? C.off : C.line}" stroke-width="1.25"/>`;
      if (p === 'bus') return `<path d="${d}" fill="none" stroke="${stale ? C.stale : C.line}" stroke-width="5"/>`;
      return `<path d="${d}" fill="none" stroke="${stale ? C.stale : C.line}" stroke-width="${p === 'detail' ? 1 : 1.75}"${dash}/>`;
    };
    let level = '', inside = '';
    if (sym.level && main) {
      const [x, y, w, h] = sym.level, min = +(this.getAttribute('min') ?? main.min ?? 0), max = +(this.getAttribute('max') ?? main.max ?? 100);
      const f = stale || main.v == null ? 0 : Math.max(0, Math.min(1, (main.v - min) / ((max - min) || 1)));
      level = `<rect x="${x}" y="${y + h * (1 - f)}" width="${w}" height="${h * f}" fill="${C.level}"/>`;
    }
    if (this.kind === 'instrument') {
      inside = `<text x="40" y="33" text-anchor="middle" font-size="15" font-weight="700" fill="${C.text}" font-family="${FONT}">${esc(this.getAttribute('function') || '')}</text>
        <text x="40" y="58" text-anchor="middle" font-size="12" font-weight="500" fill="${C.text}" font-family="${FONT}">${esc(this.getAttribute('loop') || '')}</text>`;
    }
    const [vw, vh] = sym.vb;
    const body = sym.layers.filter((l) => l[1] !== 'detail').map((l) => paint(...l)).join('');
    const details = sym.layers.filter((l) => l[1] === 'detail').map((l) => paint(...l)).join('');
    const mark = al ? badgeSvg(al.p, vw - 6, 6, al.unack) : '';
    const words = sym.words;
    const stateText = stale ? 'No data' : al ? (al.unack ? 'Alarm' : 'Alarm (acknowledged)') : words && tag ? words[running ? 0 : 1] : '';
    const valueInfo = this.vals.value || (sym.level || this.kind === 'instrument' ? main : null);
    const size = { s: 0.75, l: 1.35 }[this.getAttribute('size')] || 1;
    this.root.innerHTML = `<div class="eq" style="--w:${sym.w * size}px">
      <svg viewBox="-2 -14 ${vw + 16} ${vh + 16}" role="img" aria-label="${esc(this.getAttribute('label') || this.kind)} ${esc(stateText)}">
        <g class="${al && al.unack ? 'blink' : ''}">${body}</g>${level}${details}${inside}${mark}</svg>
      <div class="name">${esc(this.getAttribute('label') || '')}</div>
      ${valueInfo ? `<div class="v">${fmt(valueInfo, this.dec(), this.getAttribute('unit'))}</div>` : ''}
      ${stateText ? `<div class="state ${stale ? 'stale' : ''}">${stateText}</div>` : ''}</div>`;
  }
  dec() { const d = this.getAttribute('decimals'); return d == null ? undefined : +d; }
}
for (const k of Object.keys(SYMBOLS)) customElements.define(`vt-${k}`, class extends VtEquipment {});

/** <vt-value tag="raw_ph" label="Raw pH" unit="pH" decimals="2"> */
customElements.define('vt-value', class extends VtBase {
  get tagAttrs() { return ['tag']; }
  render() {
    const i = this.vals.tag, al = this.alarm(), stale = isStale(i);
    const d = this.getAttribute('decimals');
    const border = al && !stale ? `style="border-color:${C[al.p][0]};border-width:2px"` : '';
    this.root.innerHTML = `<div class="card ${stale ? 'stale' : ''}" ${border}>
      <div class="label">${esc(this.getAttribute('label') || i?.name || this.getAttribute('tag'))} ${al ? badgeHtml(al.p, al.unack) : ''}</div>
      <div class="v">${fmt(i, d == null ? undefined : +d, this.getAttribute('unit'))}</div>
      ${stale ? '<div class="state stale">No data</div>' : ''}</div>`;
  }
});

/**
 * The indices of `points` ([time ms, value], ascending) after which nothing was stored for longer than
 * usual: over three times the usual spacing and that of a neighbour (old history is coarse, not empty).
 * `silence` is the tag's `history_silence_ms`; null: silence is normal. Same rule as the web client's trendGaps.ts.
 */
export function gapsAfter(points, silence) {
  const gaps = new Set();
  if (points.length < 3 || silence == null) return gaps;
  const d = points.slice(1).map((p, i) => p[0] - points[i][0]);
  const usual = [...d].sort((a, b) => a - b)[Math.floor((d.length - 1) / 2)];
  const limit = Math.max(3 * usual, 10000, 1.5 * silence);
  d.forEach((gap, i) => { if (gap > limit && gap > 3 * Math.min(d[i - 1] ?? Infinity, d[i + 1] ?? Infinity)) gaps.add(i); });
  return gaps;
}

/** <vt-trend tag="clearwell_level" minutes="10" label="Clearwell"> live values, after the history the session may read. */
customElements.define('vt-trend', class extends VtBase {
  get tagAttrs() { return ['tag']; }
  bind() {
    // [time ms, value]; a null value breaks the line. Up to `stored` they come from the history.
    this.points = []; this.stored = 0;
    this.offs.push(onStatus((st) => { if (st === 'closed' || st === 'signed_out') this.cut(); }));
    const tag = this.getAttribute('tag'), minutes = +(this.getAttribute('minutes') || 10);
    if (tag) fetch(`/api/v1/history?range=${minutes}m&sensor=${encodeURIComponent(tag)}`, { credentials: 'include' })
      .then((r) => (r.ok ? r.json() : null)).then((h) => {
        const s = h && h.data && h.data[tag];
        if (!s) return;
        const hist = s.values.map((v, k) => [s.times ? s.times[k] : s.start + k * s.interval, v]).filter((p) => p[1] != null);
        this.stored = hist.length ? hist[hist.length - 1][0] : 0;
        this.points = hist.concat(this.points.filter((p) => p[0] > this.stored));
        this.render();
      }).catch(() => {});
    super.bind();
  }
  /** Break the line after the newest point. */
  cut() {
    const last = this.points[this.points.length - 1];
    if (last && last[1] != null) this.points.push([last[0], null]);
  }
  render() {
    const i = this.vals.tag, minutes = +(this.getAttribute('minutes') || 10);
    if (i && i.v != null && !isStale(i)) {
      const t = i.ts || Date.now();
      if (!this.points.length || this.points[this.points.length - 1][0] < t) this.points.push([t, i.v]);
    } else if (i) this.cut();
    const now = Date.now(), from = now - minutes * 60000;
    this.points = this.points.filter((p) => p[0] >= from);
    // A fixed scale: the tag's engineering range (or min/max given), never the data's own spread,
    // so a small move looks small. The normal band lies between the alarm limits.
    const num = (a, m) => { const v = this.getAttribute(a); return v != null ? +v : m != null ? +m : null; };
    let lo = num('min', i?.min), hi = num('max', i?.max);
    if (lo == null || hi == null || !(hi > lo)) {
      const ys = this.points.map((p) => p[1]).filter((v) => v != null);
      lo = ys.length ? Math.min(...ys) : 0; hi = ys.length ? Math.max(...ys) : 1;
      if (!(hi > lo)) { lo -= 1; hi += 1; }
    }
    const W = 240, H = 64, y = (v) => H - 2 - ((Math.min(hi, Math.max(lo, v)) - lo) / (hi - lo)) * (H - 4);
    const lim = i?.limits || {};
    const bandLo = lim.low_warn ?? lim.low_crit ?? lo, bandHi = lim.high_warn ?? lim.high_crit ?? hi;
    const limitLines = [lim.low_crit, lim.low_warn, lim.high_warn, lim.high_crit].filter((v) => v != null && v > lo && v < hi)
      .map((v) => `<path d="M0 ${y(v)} H${W}" stroke="${C.muted}" stroke-width="0.75" stroke-dasharray="3 3"/>`).join('');
    // Live values come only when they change, so only stored ones can show a gap by their times.
    const gaps = gapsAfter(this.points.filter((p) => p[0] <= this.stored && p[1] != null), i?.history_silence_ms);
    let d0 = '', open = false;
    this.points.forEach(([t, v], k) => {
      if (v == null) { open = false; return; }
      const at = `${(((t - from) / (now - from)) * W).toFixed(2)} ${y(v).toFixed(2)}`;
      d0 += open ? ` L${at}` : ` M${at} h0`; // h0: a point on its own is a dot
      open = !gaps.has(k);
    });
    const al = this.alarm(), stale = isStale(i), d = this.getAttribute('decimals'), unit = this.getAttribute('unit') ?? i?.unit ?? '';
    const ax = (v) => `${(+v).toFixed(d == null ? i?.decimals ?? 1 : +d)} ${esc(unit)}`;
    this.root.innerHTML = `<div class="card ${stale ? 'stale' : ''}" style="width:${W + 26}px">
      <div class="label">${esc(this.getAttribute('label') || i?.name || this.getAttribute('tag'))} · ${minutes} min ${al ? badgeHtml(al.p, al.unack) : ''}</div>
      <div class="v">${fmt(i, d == null ? undefined : +d, this.getAttribute('unit'))}</div>
      <svg viewBox="0 0 ${W} ${H}" width="${W}" height="${H}" role="img" aria-label="trend">
        <rect x="0" y="${y(bandHi)}" width="${W}" height="${Math.max(0, y(bandLo) - y(bandHi))}" fill="${C.band}"/>
        ${limitLines}
        <path d="M0 ${H - 0.5} H${W}" stroke="${C.rule}"/>
        <path d="${d0}" fill="none" stroke-linecap="round" stroke-linejoin="round" stroke="${stale ? C.stale : C.line}" stroke-width="1.5"${stale ? ' stroke-dasharray="4 3"' : ''}/></svg>
      <div class="state" style="display:flex;justify-content:space-between"><span>${ax(lo)}</span><span>${ax(hi)}</span></div></div>`;
  }
});

/** <vt-alarms max="8"> the open alarms of this page; mode="banner" shows the most urgent one on one line.
 *  Scope: by default the tags of the components on this page. path="wtp/**", device="wtp", type="pump",
 *  instance="P-101B", tags="a,b" or query='{"key":"p1*"}' scope it to an area, an asset or a tag query;
 *  scope="all" shows every alarm of the plant. */
customElements.define('vt-alarms', class extends VtBase {
  get tagAttrs() { return []; }
  bind() {
    this.scoped = null;
    this.offs.push(onStatus((st) => { if (st === 'open') this.resolveScope(); this.render(); }));
    super.bind();
  }
  /** The query given by attributes, if any. */
  query() {
    const q = {};
    for (const a of ['path', 'device', 'type', 'instance']) if (this.getAttribute(a)) q[a] = this.getAttribute(a);
    if (this.getAttribute('query')) { try { Object.assign(q, JSON.parse(this.getAttribute('query'))); } catch { /* ignore */ } }
    return Object.keys(q).length ? q : null;
  }
  resolveScope() {
    const q = this.query();
    if (q) live().find(q).then((tags) => { this.scoped = new Set(tags.map((t) => t.key)); this.render(); }, () => {});
  }
  inScope(a) {
    if (this.getAttribute('scope') === 'all') return true;
    if (this.getAttribute('tags')) return this.getAttribute('tags').split(',').map((t) => t.trim()).includes(a.tag);
    if (this.query()) return !!(this.scoped && this.scoped.has(a.tag));
    return pageTags.has(a.tag);
  }
  render() {
    const list = (this.alarms || []).filter((a) => this.inScope(a)).sort((a, b) => priorityOf(a) - priorityOf(b) || unacked(b) - unacked(a) || b.ts - a.ts);
    const canAck = !!(shared && shared.info && shared.info.can_write);
    const ack = (a) => (unacked(a) ? `<button data-ack="${a.id}" ${canAck ? '' : 'disabled title="Read-only access"'}>Acknowledge</button>` : '<span class="muted">Acknowledged</span>');
    const when = (a) => (a.ts ? new Date(a.ts * 1000).toLocaleTimeString() : '');
    if (this.getAttribute('mode') === 'banner') {
      const a = list[0];
      this.root.innerHTML = `<div class="card" style="display:flex;gap:10px;align-items:center;${a && unacked(a) ? `border-color:${C[priorityOf(a)][0]}` : ''}">
        ${a ? `${badgeHtml(priorityOf(a), unacked(a))}<span class="name">${esc(a.name || a.tag)}</span><span>${esc(a.message || '')}</span>
        <span class="muted">${when(a)} · ${list.length} open</span>${ack(a)}` : '<span class="muted">No open alarms</span>'}</div>`;
    } else {
      const rows = list.slice(0, +(this.getAttribute('max') || 8)).map((a) => `<tr><td>${badgeHtml(priorityOf(a), unacked(a))}</td>
        <td class="muted">${when(a)}</td><td class="name">${esc(a.name || a.tag)}</td><td>${esc(a.message || '')}</td><td>${ack(a)}</td></tr>`).join('');
      this.root.innerHTML = `<div class="card" style="display:block"><div class="label">Open alarms (${list.length})</div>
        ${rows ? `<table><tr><th></th><th>Time</th><th>Tag</th><th>Message</th><th></th></tr>${rows}</table>` : '<p class="muted">No open alarms</p>'}</div>`;
    }
    this.root.querySelectorAll('[data-ack]').forEach((b) => (b.onclick = () => live().ackAlarm(+b.dataset.ack).catch((e) => alert(e.message))));
  }
});

/** <vt-button tag="p101a_run" value="0" label="Stop P-101A" confirm="Stop the duty intake pump?"> disabled when read only. */
customElements.define('vt-button', class extends VtBase {
  get tagAttrs() { return []; }
  bind() { this.offs.push(onStatus(() => this.render())); this.render(); }
  render() {
    const can = !!(shared && shared.info && shared.info.can_write);
    this.root.innerHTML = `<button ${can ? '' : 'disabled title="Read-only access"'}>${esc(this.getAttribute('label') || 'Write')}</button><span class="state" style="margin-left:8px"></span>`;
    const out = this.root.querySelector('.state');
    this.root.querySelector('button').onclick = () => {
      const q = this.getAttribute('confirm');
      if (q && !confirm(q)) return;
      out.textContent = 'Sending…';
      live().write(this.getAttribute('tag'), +this.getAttribute('value')).then((r) => (out.textContent = r.status === 'acked' ? 'Done' : 'Queued'),
        (e) => (out.textContent = e.message));
    };
  }
});

/** <vt-status> connection, user and a sign-in form when signed out. */
customElements.define('vt-status', class extends VtBase {
  get tagAttrs() { return []; }
  bind() { this.offs.push(onStatus((s, d) => { this.s = s; this.d = d; this.render(); })); }
  render() {
    const i = shared && shared.info;
    if (this.s === 'signed_out') {
      this.root.innerHTML = `<form class="card" style="display:flex;gap:8px;align-items:center"><span class="muted">${esc(this.d?.code === 'admin_refused' ? 'Admin accounts cannot open custom pages. Sign in as an operator or viewer.' : 'Sign in to see live values')}</span>
        <input name="u" placeholder="User" autocomplete="username" aria-label="User"><input name="p" type="password" placeholder="Password" autocomplete="current-password" aria-label="Password"><button>Sign in</button></form>`;
      this.root.querySelector('form').onsubmit = async (e) => {
        e.preventDefault();
        const f = e.target;
        const r = await fetch('/api/v1/auth/login', { method: 'POST', credentials: 'include', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ username: f.u.value, password: f.p.value }) });
        if (r.ok) live().reconnect(); else f.querySelector('span').textContent = 'Sign-in refused';
      };
      return;
    }
    const text = this.s === 'open' && i ? `Live · ${esc(i.user)} (${esc(i.role)}${i.can_write ? '' : ', read only'})` : this.s === 'connecting' ? 'Connecting…' : 'Disconnected, reconnecting…';
    this.root.innerHTML = `<span class="${this.s === 'open' ? 'muted' : 'state stale'}">${text}</span>`;
  }
});
