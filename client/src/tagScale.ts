// The scale of a tag as gauges, meters and bars draw it: where a value lies,
// which stretches are outside its limits, and round figures for the axis.

import type { SensorConfig, SensorData } from './types.ts'
import { shownValue, valueStyle } from './valueStyle.ts'

export interface Band { from: number; to: number; level: 'warn' | 'crit' }

export interface TagLimits { highWarn: number | null; highCrit: number | null; lowWarn: number | null; lowCrit: number | null }

type TagLike = Pick<SensorConfig, 'min_val' | 'max_val' | 'warn_val' | 'crit_val' | 'source_config'>

/**
 * The limits that raise alarms, by the server's rule (`alarm_eval::high_limit`):
 * a high limit counts when its flag says so, or without a flag when it is above
 * zero, as unset ones are stored as 0. Low limits are in the tag's config.
 */
export function tagLimits(s: Partial<TagLike> | undefined): TagLimits {
  let cfg: Record<string, unknown> = {}
  try { cfg = JSON.parse(s?.source_config || '{}') ?? {} } catch { /* a tag without readable config has no low limits */ }
  const high = (v: number | undefined, flag: unknown) => (v != null && (flag === true || (flag !== false && v > 0)) ? v : null)
  const low = (v: unknown) => (typeof v === 'number' ? v : null)
  return { highWarn: high(s?.warn_val, cfg.warn_enabled), highCrit: high(s?.crit_val, cfg.crit_enabled), lowWarn: low(cfg.low_warn), lowCrit: low(cfg.low_crit) }
}

/** The stretches outside the limits, as fractions (0..1) of the scale, low end first. None for a tag without limits. */
export function limitBands(min: number, max: number, l: TagLimits): Band[] {
  const at = (v: number) => Math.max(0, Math.min(1, (v - min) / (max - min || 1)))
  const bands: Band[] = []
  const add = (from: number, to: number, level: Band['level']) => { if (to - from > 1e-6) bands.push({ from, to, level }) }
  const lc = l.lowCrit != null ? at(l.lowCrit) : 0
  add(0, lc, 'crit')
  if (l.lowWarn != null) add(lc, at(l.lowWarn), 'warn')
  const hc = l.highCrit != null ? at(l.highCrit) : 1
  if (l.highWarn != null) add(at(l.highWarn), hc, 'warn')
  add(hc, 1, 'crit')
  return bands
}

/** Round figures within min..max, at most `count` steps apart, each written with just enough decimals to differ. */
export function niceTicks(min: number, max: number, count = 5): { at: number; label: string }[] {
  const span = max - min
  if (!(span > 0) || !Number.isFinite(span)) return []
  const raw = span / count, pow = 10 ** Math.floor(Math.log10(raw))
  const step = pow * ([1, 2, 2.5, 5, 10].find(m => m * pow >= raw * 0.999) ?? 10)
  const digits = Math.min(6, Math.max(0, [0, 1, 2, 3, 4, 5, 6].find(d => Math.abs(step * 10 ** d - Math.round(step * 10 ** d)) < 1e-6) ?? 6))
  const out: { at: number; label: string }[] = []
  for (let i = Math.ceil(min / step - 1e-9); i * step <= max + step * 1e-9; i++) out.push({ at: (i * step - min) / span, label: scaleFigure(i * step, digits) })
  return out
}

/** An end of the scale: as short as it can be said (0, 7.5, 10 k, 2.5 M). */
export function scaleFigure(v: number, digits?: number): string {
  if (Math.abs(v) >= 1_000_000) return `${Number((v / 1_000_000).toFixed(2))} M`
  if (Math.abs(v) >= 10_000) return `${Number((v / 1000).toFixed(1))} k`
  return digits === undefined ? String(Number(v.toFixed(2))) : (v === 0 ? 0 : v).toFixed(digits)
}

export interface TagScale {
  min: number; max: number; unit: string
  /** The figure to show; a dash without a reading. */
  text: string
  hasValue: boolean
  /** Where the value lies, 0..1. */
  pct: number
  bands: Band[]
  /** The alarm or quality colour from the server's verdict, else `normal`. */
  color: string
}

/** Everything a gauge needs to draw a tag. The colour follows the tag's alarm state, never a guess from the limits. */
export function tagScale(sensor: SensorConfig | undefined, data: SensorData | undefined, normal = 'var(--ok)'): TagScale {
  const min = sensor?.min_val ?? 0, max = sensor?.max_val ?? 100
  const value = shownValue(data)
  return {
    min, max, unit: sensor?.unit ?? '',
    text: value === null ? '—' : value.toFixed(sensor?.decimals ?? 1),
    hasValue: value !== null,
    pct: value === null ? 0 : Math.max(0, Math.min(1, (value - min) / (max - min || 1))),
    bands: limitBands(min, max, tagLimits(sensor)),
    color: valueStyle(data).color ?? normal,
  }
}

/** Line and slice colours of charts with several tags. None is an alarm colour, and neighbours are told apart easily. */
export const SERIES_COLORS = ['var(--series-1)', 'var(--series-2)', 'var(--series-3)', 'var(--series-4)', 'var(--series-5)', 'var(--series-6)', 'var(--series-7)', 'var(--series-8)']
