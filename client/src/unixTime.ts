// The server stores and compares timestamps in Unix seconds; JavaScript dates are milliseconds.

/** Unix seconds for a `datetime-local`/date input value, or undefined when it does not parse. */
export function unixSecsFromInput(value: string): number | undefined {
  const ms = new Date(value).getTime()
  return Number.isNaN(ms) ? undefined : Math.floor(ms / 1000)
}

/** The value of a `datetime-local` input for a time in milliseconds: the browser's local time, which is how the input is read back. */
export function toLocalDatetime(ms: number): string {
  const d = new Date(ms)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`
}

/** The value of a date input for a time in milliseconds: the browser's local day, which `toISOString` is not. */
export function toLocalDate(ms: number = Date.now()): string {
  return toLocalDatetime(ms).slice(0, 10)
}

export type ShiftPeriod = 'morning' | 'afternoon' | 'night'

/** A shift and its [from, to) in Unix seconds. */
export interface ShiftWindow {
  /** The local date the shift started on: after midnight the night shift still has yesterday's. */
  shift_date: string
  shift_period: ShiftPeriod
  from: number
  to: number
}

/**
 * The shift in progress on the browser's clock: morning 06-14, afternoon 14-22, night 22-06.
 * The server keeps UTC only, so the client tells it which hours to report on.
 */
export function currentShift(ms: number = Date.now()): ShiftWindow {
  const now = new Date(ms)
  const h = now.getHours()
  const shift_period = h >= 6 && h < 14 ? 'morning' : h >= 14 && h < 22 ? 'afternoon' : 'night'
  const start = { morning: 6, afternoon: 14, night: 22 }[shift_period]
  // The Date constructor counts wall-clock hours, so a night with a clock change is 7 or 9 hours long.
  const at = (hour: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate() - (h < 6 ? 1 : 0), hour).getTime()
  return { shift_date: toLocalDate(at(start)), shift_period, from: at(start) / 1000, to: at(start + 8) / 1000 }
}

/** Date and time of a Unix-seconds timestamp in the browser's locale. */
export function fmtUnixSecs(secs: number): string {
  return new Date(secs * 1000).toLocaleString(undefined, {
    year: 'numeric', month: 'short', day: '2-digit',
    hour: '2-digit', minute: '2-digit', hour12: false,
  })
}

/** Whether a Unix-seconds timestamp lies in the past. */
export function isPastUnixSecs(secs: number, nowMs: number = Date.now()): boolean {
  return secs < nowMs / 1000
}

/** Time of day (HH:MM:SS, 24 h) of a Unix-seconds timestamp in the browser's locale. */
export function fmtUnixSecsClock(secs: number): string {
  return new Date(secs * 1000).toLocaleTimeString('en-US', {
    hour12: false, hour: '2-digit', minute: '2-digit', second: '2-digit',
  })
}

/** Audit-log `from`/`to` query values (Unix seconds) for two `datetime-local` inputs; empty or invalid inputs are omitted. */
export function auditRangeParams(from: string, to: string): { from?: number; to?: number } {
  const out: { from?: number; to?: number } = {}
  const f = from ? unixSecsFromInput(from) : undefined
  const t = to ? unixSecsFromInput(to) : undefined
  if (f !== undefined) out.from = f
  if (t !== undefined) out.to = t
  return out
}
