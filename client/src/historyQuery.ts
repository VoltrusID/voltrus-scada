import type { DataPoint } from './types'

export interface HistoryQuery {
  range: string
  /** Limit the answer to one screen's tags. Omitted or `all`: every tag. */
  screen?: string
  /** Limit the answer to one tag key. */
  sensor?: string
  detail?: 'auto' | 'full'
  /** `sampling`, `avg` or `minmax`; only sent with auto detail. */
  agg?: string
  /** Key the answer's `data` by data source id: tag keys are not unique. Omitted: by tag key. */
  keyedBy?: 'id'
  /** Most points per tag worth drawing, e.g. the chart's width in pixels. The server never answers more than its own caps. */
  points?: number
}

/** Points per tag a chart as wide as the window can show: one per device pixel, 200 to 2000. */
export function chartPoints(width = typeof window === 'undefined' ? 1000 : window.innerWidth * (window.devicePixelRatio || 1)): number {
  return Math.min(2000, Math.max(200, Math.round(width)))
}

/** The `GET /api/v1/history` URL for a query. */
export function historyUrl(q: HistoryQuery): string {
  const params = new URLSearchParams({ range: q.range })
  if (q.screen && q.screen !== 'all') params.set('screen', q.screen)
  if (q.sensor) params.set('sensor', q.sensor)
  if (q.keyedBy) params.set('keyed_by', q.keyedBy)
  if (q.detail === 'full') params.set('detail', 'full')
  else if (q.agg) params.set('agg', q.agg)
  if (q.points && q.points > 0) params.set('points', String(Math.round(q.points)))
  return `/api/v1/history?${params}`
}

export interface CsvQuery {
  range: string
  /** The tag's key, and its device: tag keys are not unique. */
  sensor: string
  device?: string
  detail?: 'auto' | 'full'
  /** `sampling`, `avg` or `minmax`; only sent with auto detail. */
  agg?: string
}

/** The `GET /api/v1/export/csv` URL of one tag: the points `historyUrl` draws for the same range, detail and agg. */
export function csvExportUrl(q: CsvQuery): string {
  const params = new URLSearchParams({ sensor: q.sensor, range: q.range })
  if (q.device) params.set('device', q.device)
  if (q.detail === 'full') params.set('detail', 'full')
  else if (q.agg) params.set('agg', q.agg)
  return `/api/v1/export/csv?${params}`
}

export interface BandPoint { time: number; lo: number; hi: number }

/**
 * A series' min/max band as chart data: epoch seconds, ascending and unique,
 * without points that lack either edge.
 */
export function bandPoints(points: DataPoint[]): BandPoint[] {
  const byTime = new Map<number, BandPoint>()
  for (const p of points) {
    const { lo, hi } = p
    if (lo === null || lo === undefined || !Number.isFinite(lo)) continue
    if (hi === null || hi === undefined || !Number.isFinite(hi)) continue
    const time = p.ts / 1000
    byTime.set(time, { time, lo, hi })
  }
  return [...byTime.values()].sort((a, b) => a.time - b.time)
}
