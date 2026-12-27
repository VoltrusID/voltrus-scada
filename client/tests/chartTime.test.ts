// The trend chart's axis was in UTC while the footer clock beside it was local time.
process.env.TZ = 'Asia/Jakarta' // UTC+7, no daylight saving
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { Time } from 'lightweight-charts'
import { TICK_MARK_CHARS, localCrosshairTime, localTickMark } from '../src/chartTime.ts'
import { toLocalDate, toLocalDatetime, unixSecsFromInput } from '../src/unixTime.ts'

const at = (iso: string) => (Date.parse(iso) / 1000) as Time
const [DAY, TIME, SECONDS] = [2, 3, 4]

test('times are in the browser time zone', () => {
  assert.equal(localTickMark(at('2026-12-26T14:53:16Z'), TIME, 'en'), '21:53')
  assert.equal(localTickMark(at('2026-12-26T14:53:16Z'), SECONDS, 'en'), '21:53:16')
  assert.equal(localTickMark(at('2026-12-26T17:00:00Z'), TIME, 'en'), '00:00')
  assert.equal(localCrosshairTime(at('2026-12-26T18:00:05Z')), '27 Dec 2026 01:00:05')
})

test('a day mark away from local midnight names its hour', () => {
  const label = localTickMark(at('2026-12-27T00:00:00Z'), DAY, 'en')
  assert.equal(label, '27 Dec 07:00')
  assert.ok(label!.length <= TICK_MARK_CHARS)
  assert.equal(localTickMark(at('2026-12-26T17:00:00Z'), DAY, 'en'), '27 Dec')
})

// Editing a note filled its time field in UTC and read it back as local time, which moved the note on the chart.
test('a time put in a datetime-local field is read back as the same time', () => {
  const secs = Date.parse('2026-12-26T14:53:00Z') / 1000
  assert.equal(toLocalDatetime(secs * 1000), '2026-12-26T21:53')
  assert.equal(unixSecsFromInput(toLocalDatetime(secs * 1000)), secs)
})

// Shift handovers and maintenance entries started on yesterday's date until 07:00 in UTC+7.
test('the default of a date field is the local day', () => {
  assert.equal(toLocalDate(Date.parse('2026-12-26T18:30:00Z')), '2026-12-27')
  assert.equal(toLocalDate(Date.parse('2026-12-26T16:59:00Z')), '2026-12-26')
})
