import { useRef, useEffect, lazy, Suspense } from 'react';
import { safeMinMax, toHexColor, themeColor } from './styles';
import { useCanvasSize } from './hooks/useCanvasSize';
import { useInView } from './hooks/useInView';
import { limitBands, tagLimits, type TagScale } from './tagScale';
import { Dial, DialFigure, ScaleEnds } from './scada2/widgets/Dial';
import { gapsAfter, splitAtGaps } from './trendGaps';
import type { DataPoint } from './types';
import { useTheme } from './ThemeContext';
import { sparklineAxis } from './sparklineAxis';

/** Size the backing store only when it changed: assigning width reallocates and clears the canvas. */
function fitCanvas(cv: HTMLCanvasElement, w: number, h: number, dpr: number) {
  const bw = Math.round(w * dpr), bh = Math.round(h * dpr);
  if (cv.width !== bw) cv.width = bw;
  if (cv.height !== bh) cv.height = bh;
}

/** A colour for canvas drawing: `var(--name)` is read from the theme, anything else is used as it is. */
function canvasColor(color: string): string {
  const name = color.match(/^var\((--[\w-]+)\)$/)?.[1];
  return name ? themeColor(name, '#85858e') : color;
}

// ── Sparkline ──

/** Minimum time between two redraws of one sparkline: 4 per second is smooth for a 300-point trend. */
export const SPARKLINE_MIN_MS = 250;
type DrawRef = { current: () => void };
const pendingDraws = new Map<DrawRef, { last: { current: number } }>();
let flushTimer: ReturnType<typeof setTimeout> | null = null;
let frameRequested = false;

function flushSparklines() {
  flushTimer = null;
  const now = performance.now();
  let wait = Infinity;
  for (const [ref, { last }] of pendingDraws) {
    const due = last.current + SPARKLINE_MIN_MS - now;
    if (due > 0) { wait = Math.min(wait, due); continue; }
    pendingDraws.delete(ref);
    last.current = now;
    ref.current();
  }
  if (pendingDraws.size > 0) flushTimer = setTimeout(() => { flushTimer = null; requestFlush(); }, wait);
}

/** Runs the pending draws in a task right after the next frame is painted, not before it. */
function requestFlush() {
  if (frameRequested) return;
  frameRequested = true;
  requestAnimationFrame(() => {
    frameRequested = false;
    if (flushTimer === null) flushTimer = setTimeout(flushSparklines, 0);
  });
}

function scheduleSparkline(ref: DrawRef, last: { current: number }) {
  pendingDraws.set(ref, { last });
  if (flushTimer === null) requestFlush();
}

function cancelSparkline(ref: DrawRef) {
  pendingDraws.delete(ref);
}

export function SparklineChart({ points, silenceMs, color: rawColor, warn, crit, min, max, simulated, stale }: { points: DataPoint[]; silenceMs?: number; color: string; warn: number; crit: number; min?: number; max?: number; simulated?: boolean; stale?: boolean }) {
  const containerRef = useRef<HTMLDivElement>(null)
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const size = useCanvasSize(containerRef)
  const inView = useInView(containerRef)
  const { resolvedTheme } = useTheme()

  // Drawing is off the path of the live value: the value text paints first, the trend follows right after
  // that frame, at most every SPARKLINE_MIN_MS per card. Each poll re-sends every tag, so a grid of 100 cards
  // would otherwise redraw 100 canvases before the frame that shows one changed value.
  const draw = () => {
    const cv = canvasRef.current;
    // Off-screen cards skip the redraw; scrolling one into view draws the latest data.
    if (!cv || points.length < 2 || !inView) return;
    const ctx = cv.getContext('2d')!
    const { width: W, height: H, dpr } = size
    if (W <= 0 || H <= 0) return

    fitCanvas(cv, W, H, dpr); ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const color = toHexColor(canvasColor(rawColor.replace(/"/g, '')));
    // The shape and the limits; the figures are the value above and the full chart one click away.
    const pL = 8, pR = 10, pT = 8, pB = 6, cW = W - pL - pR, cH = H - pT - pB;
    ctx.clearRect(0, 0, W, H);
    ctx.lineWidth = 1;
    const [rawMin, rawMax] = safeMinMax(points.map(p => p.value));
    const { yMin, yMax } = sparklineAxis(rawMin, rawMax, min, max);
    const t0 = points[0].ts, span = points[points.length - 1].ts - t0 || 1;
    const toX = (ts: number) => pL + ((ts - t0) / span) * cW;
    const toY = (v: number) => pT + cH - ((v - yMin) / (yMax - yMin)) * cH;
    ctx.setLineDash([4, 4]);
    if (warn >= yMin && warn <= yMax) { ctx.strokeStyle = toHexColor(themeColor('--warn', '#ffb340')) + '99'; ctx.beginPath(); ctx.moveTo(pL, toY(warn)); ctx.lineTo(W - pR, toY(warn)); ctx.stroke(); }
    if (crit >= yMin && crit <= yMax) { ctx.strokeStyle = toHexColor(themeColor('--crit', '#ff6b6b')) + '99'; ctx.beginPath(); ctx.moveTo(pL, toY(crit)); ctx.lineTo(W - pR, toY(crit)); ctx.stroke(); }
    ctx.setLineDash([]);
    if (simulated) ctx.setLineDash([6, 4]);
    ctx.strokeStyle = color; ctx.lineWidth = 2; ctx.lineJoin = 'round'; ctx.lineCap = 'round';
    const g = ctx.createLinearGradient(0, pT, 0, pT + cH); g.addColorStop(0, color + '30'); g.addColorStop(1, color + '00');
    ctx.fillStyle = g;
    // One stroke per stretch with data: a gap stays open. A sample on its own is a dot (round caps).
    for (const part of splitAtGaps(points, gapsAfter(points.map(p => p.ts), silenceMs))) {
      const fx = toX(part[0].ts), ex = toX(part[part.length - 1].ts);
      ctx.beginPath(); ctx.moveTo(fx, toY(part[0].value));
      for (const p of part) ctx.lineTo(toX(p.ts), toY(p.value));
      ctx.stroke();
      ctx.lineTo(ex, pT + cH); ctx.lineTo(fx, pT + cH); ctx.closePath(); ctx.fill();
    }
    // The dot marks the current value: none while there is no reading.
    if (stale) return;
    const last = points[points.length - 1], lx = toX(last.ts), cy = toY(last.value);
    ctx.beginPath(); ctx.arc(lx, cy, 4, 0, Math.PI * 2); ctx.fillStyle = color; ctx.fill();
  };
  const drawRef = useRef(draw);
  drawRef.current = draw;
  const lastDrawRef = useRef(0);
  useEffect(() => scheduleSparkline(drawRef, lastDrawRef), [points, silenceMs, rawColor, resolvedTheme, warn, crit, min, max, size, simulated, stale, inView]);
  useEffect(() => () => cancelSparkline(drawRef), []);

  return <div ref={containerRef} style={{ width: '100%', height: '100%' }}><canvas ref={canvasRef} style={{ display: 'block', width: '100%', height: '100%' }} /></div>;
}

// ── Big Number ──

function BigNumberChart({ value, valueColor, unit, color: rawColor, warn, crit, decimals }: {
  value: number | null; valueColor?: string; unit: string; color: string; warn: number; crit: number; decimals: number;
}) {
  const color = rawColor.replace(/"/g, '');
  const st = value == null ? 'none' : value >= crit ? 'critical' : value >= warn ? 'warning' : 'normal';
  const stCol = valueColor ?? (st === 'none' ? 'var(--muted)' : st === 'critical' ? 'var(--crit)' : st === 'warning' ? 'var(--warn)' : color);
  const pct = value != null && warn > 0 ? Math.min((value / (crit || warn)) * 100, 100) : 0;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center', height: '100%', padding: '10px 16px' }}>
      <div style={{ fontFamily: "var(--font-mono)", fontSize: 48, fontWeight: 800, color: stCol, lineHeight: 1.1 }}>
        {value != null ? value.toFixed(decimals) : '—'}
      </div>
      {unit && <div style={{ fontSize: 14, color: 'var(--muted)', marginTop: 4, textTransform: 'uppercase', letterSpacing: '.06em' }}>{unit}</div>}
      <div style={{ width: '80%', height: 4, borderRadius: 2, background: 'var(--border)', marginTop: 12 }}>
        <div style={{ height: '100%', borderRadius: 2, background: stCol, width: `${pct}%`, transition: 'width 0.3s' }} />
      </div>
    </div>
  );
}

// ── Gauge ──

function GaugeChart({ value, valueColor, min, max, warn, crit, color, decimals, unit }: {
  value: number | null; valueColor?: string; min: number; max: number; warn: number; crit: number; color: string; decimals: number; unit: string;
}) {
  const scale: TagScale = {
    min, max, unit,
    text: value == null ? '—' : value.toFixed(decimals),
    hasValue: value != null,
    pct: value == null ? 0 : Math.max(0, Math.min(1, (value - min) / (max - min || 1))),
    bands: limitBands(min, max, tagLimits({ warn_val: warn, crit_val: crit })),
    color: valueColor ?? color.replace(/"/g, ''),
  };
  return (
    <svg viewBox="0 0 200 118" style={{ width: '100%', height: '100%', display: 'block' }} preserveAspectRatio="xMidYMid meet">
      <Dial scale={scale} cx={100} cy={94} r={80} width={14} start={180} sweep={180} ticks />
      <DialFigure text={scale.text} x={100} y={88} size={38} room={116} />
      <text x={100} y={107} textAnchor="middle" fontSize={13} fill="var(--text-muted)">{unit}</text>
      <ScaleEnds scale={scale} x1={20} x2={180} y={114} />
    </svg>
  );
}

// ── Image Card ──

function ImageCard({ imageUrl }: { imageUrl: string }) {
  if (!imageUrl) {
    return (
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'center', height: '100%', color: 'var(--muted)', fontSize: 12 }}>
        No image configured
      </div>
    );
  }
  return (
    <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'center', height: '100%', padding: 8, overflow: 'hidden' }}>
      <img src={imageUrl} alt="" style={{ maxWidth: '100%', maxHeight: '100%', objectFit: 'contain', borderRadius: 6 }} />
    </div>
  );
}

// ── Text (Markdown) ──

// marked and DOMPurify only load when a text card is on screen.
const TextCard = lazy(() => import('./TextCard').then(m => ({ default: m.TextCard })));

// ── Dispatcher ──

export interface ChartProps {
  chartType: string;
  data: DataPoint[];
  /** See `normalSilenceMs`: a sparkline is left open where the tag has no data. */
  silenceMs?: number;
  /** The number to show; null when there is no reading. Left out: the last point of `data`. */
  value?: number | null;
  /** Colour of a value that is not normal (valueStyle.ts); left out: the tag's own. */
  valueColor?: string;
  color: string;
  warn: number;
  crit: number;
  min: number;
  max: number;
  decimals: number;
  unit: string;
  imageUrl?: string;
  textContent?: string;
  simulated?: boolean;
}

export function Chart({ chartType, data: rawData, silenceMs, value: given, valueColor, color, warn, crit, min, max, decimals, unit, imageUrl, textContent, simulated }: ChartProps) {
  const data = rawData.filter(p => p.value != null && !Number.isNaN(p.value));
  const value = given !== undefined ? given : data.length > 0 ? data[data.length - 1].value : null;

  switch (chartType) {
    case 'bignumber':
      return <BigNumberChart value={value} valueColor={valueColor} unit={unit} color={color} warn={warn} crit={crit} decimals={decimals} />;
    case 'gauge':
      return <GaugeChart value={value} valueColor={valueColor} min={min} max={max} warn={warn} crit={crit} color={color} decimals={decimals} unit={unit} />;
    case 'image':
      return <ImageCard imageUrl={imageUrl || ''} />;
    case 'text':
      return <Suspense fallback={null}><TextCard text={textContent || ''} /></Suspense>;
    default:
      return <SparklineChart points={data} silenceMs={silenceMs} color={color} warn={warn} crit={crit} min={min} max={max} simulated={simulated} stale={given === null} />;
  }
}
