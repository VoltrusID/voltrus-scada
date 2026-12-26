import type { TickMarkFormatter, Time } from 'lightweight-charts'

// lightweight-charts labels its time axis in UTC. These formatters write the same
// instants in the browser's time zone, as the footer clock and the rest of the UI do.

/** TickMarkType.Time and TickMarkType.TimeWithSeconds; the lower types mark a new day, month or year. */
const TIME = 3
const TIME_WITH_SECONDS = 4

const date = (time: Time) => new Date((time as number) * 1000)

function clock(d: Date, seconds: boolean): string {
  return d.toLocaleTimeString('en-GB', { hourCycle: 'h23', hour: '2-digit', minute: '2-digit', ...(seconds ? { second: '2-digit' } : {}) })
}

const day = (d: Date) => d.toLocaleDateString('en-GB', { day: 'numeric', month: 'short' })

/** The longest tick label ("27 Dec 07:00"), for the axis to space its marks. */
export const TICK_MARK_CHARS = 12

/**
 * An axis label. The library puts its day marks at midnight UTC, which is
 * another hour of the local day in most time zones, so the hour is added there.
 */
export const localTickMark: TickMarkFormatter = (time, type) => {
  const d = date(time)
  if (type === TIME || type === TIME_WITH_SECONDS) return clock(d, type === TIME_WITH_SECONDS)
  return d.getHours() === 0 && d.getMinutes() === 0 ? day(d) : `${day(d)} ${clock(d, false)}`
}

/** The crosshair label: date and time to the second. */
export function localCrosshairTime(time: Time): string {
  const d = date(time)
  return `${day(d)} ${d.getFullYear()} ${clock(d, true)}`
}
