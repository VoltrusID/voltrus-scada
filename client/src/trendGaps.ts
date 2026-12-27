import type { LineData, Time, WhitespaceData } from 'lightweight-charts'
import type { SensorConfig } from './types'
import { readHistoryDeadband } from './historyDeadband.ts'

// History has points only where samples were stored. These helpers find the
// stretches without data, so a chart leaves them open instead of joining the
// samples on both sides.

/** Types whose value is stored when it changes, not on every poll: silence is normal for them. */
const STORED_ON_CHANGE = new Set(['opcua', 'iec104', 'internal'])

/** A shorter stretch is never a gap: one late or missed poll of a fast tag. */
const MIN_GAP_MS = 10_000

/**
 * The longest silence (ms) that is normal for a tag which is not stored on every reading:
 * its deadband's heartbeat, or Infinity without one. 0 for a tag that stores every reading.
 */
export function normalSilenceMs(sensor: Pick<SensorConfig, 'source_type' | 'source_config'>): number {
  let cfg: Record<string, unknown> = {}
  try { cfg = JSON.parse(sensor.source_config || '{}') ?? {} } catch { /* not JSON: no deadband */ }
  const band = readHistoryDeadband(cfg)
  if (band.value !== '') return band.maxInterval ? Number(band.maxInterval) * 1000 : Infinity
  return STORED_ON_CHANGE.has(sensor.source_type) ? Infinity : 0
}

function median(sorted: number[]): number {
  return sorted[Math.floor((sorted.length - 1) / 2)]
}

function spacings(times: number[]): number[] {
  return times.slice(1).map((t, i) => t - times[i])
}

/**
 * The indices after which a series has no data until its next point. `times` are ascending ms.
 * A gap is over three times the usual spacing, and over three times that of a neighbour: old
 * history is kept hourly or daily, and that part of a long range is coarse, not empty.
 */
export function gapsAfter(times: number[], silenceMs = 0): Set<number> {
  const gaps = new Set<number>()
  if (times.length < 3 || silenceMs === Infinity) return gaps
  const d = spacings(times)
  const limit = Math.max(3 * median([...d].sort((a, b) => a - b)), MIN_GAP_MS, 1.5 * silenceMs)
  d.forEach((gap, i) => {
    if (gap > limit && gap > 3 * Math.min(d[i - 1] ?? Infinity, d[i + 1] ?? Infinity)) gaps.add(i)
  })
  return gaps
}

/** `items` cut after each index in `gaps`. */
export function splitAtGaps<T>(items: T[], gaps: Set<number>): T[][] {
  const out: T[][] = []
  let from = 0
  for (const i of [...gaps].sort((a, b) => a - b)) {
    out.push(items.slice(from, i + 1))
    from = i + 1
  }
  if (from < items.length) out.push(items.slice(from))
  return out
}

/** SVG path of a series, open at its gaps; a sample alone between two gaps is a dot (with round line caps). */
export function pathWithGaps<T>(points: T[], gaps: Set<number>, x: (p: T) => number, y: (p: T) => number): string {
  return splitAtGaps(points, gaps).map(part => {
    const d = part.map((p, i) => `${i === 0 ? 'M' : 'L'}${x(p).toFixed(1)} ${y(p).toFixed(1)}`).join(' ')
    return part.length === 1 ? `${d} h0` : d
  }).join(' ')
}

// ── lightweight-charts ──

export type ChartItem = LineData<Time> | WhitespaceData<Time>

export interface ChartSeries {
  data: ChartItem[]
  /** Blank times were added, so points are not evenly spaced. */
  uneven: boolean
  /** Samples alone between two gaps: no line reaches them. */
  lone: LineData<Time>[]
}

/** Most blank times added to one series. */
const MAX_BLANKS = 2000

/**
 * A series as the chart needs it. Its axis gives every time in the data the same width however
 * far apart they are, so stretches wider than usual are filled with blank times, and the
 * line out of the last point before a gap is made invisible (a line's colour is its first point's).
 * `points` are ascending with unique times in seconds.
 */
export function chartSeries(points: LineData<Time>[], silenceMs = 0): ChartSeries {
  if (points.length < 3) return { data: points, uneven: false, lone: [] }
  const secs = points.map(p => p.time as number)
  const gaps = gapsAfter(secs.map(t => t * 1000), silenceMs)
  const usual = median(spacings(secs).sort((a, b) => a - b))
  const step = Math.max(1, usual, (secs[secs.length - 1] - secs[0]) / MAX_BLANKS)
  const data: ChartItem[] = []
  points.forEach((p, i) => {
    data.push(gaps.has(i) ? { ...p, color: 'transparent' } : p)
    if (i + 1 === points.length) return
    const blanks = Math.round((secs[i + 1] - secs[i]) / step) - 1
    for (let k = 1; k <= blanks; k++) {
      const t = Math.round(secs[i] + k * step)
      if (t > secs[i] && t < secs[i + 1]) data.push({ time: t as Time })
    }
  })
  const lone = gaps.size ? splitAtGaps(points, gaps).filter(part => part.length === 1).map(part => part[0]) : []
  return { data, uneven: data.length > points.length, lone }
}
