// SCADA-15 W5: the API-key panel sent expires_at in milliseconds (keys never expired on the
// seconds-based server) and formatted second timestamps as milliseconds.
process.env.TZ = 'Asia/Jakarta' // UTC+7, no daylight saving
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { currentShift, fmtUnixSecs, isPastUnixSecs, unixSecsFromInput } from '../src/unixTime.ts'

test('expiry input becomes Unix seconds', () => {
  assert.equal(unixSecsFromInput('2026-11-01T00:00:00Z'), 1793491200)
  assert.equal(unixSecsFromInput('not a date'), undefined)
})

test('past check compares seconds with now', () => {
  const now = Date.UTC(2026, 9, 27, 12)
  assert.equal(isPastUnixSecs(now / 1000 - 60, now), true)
  assert.equal(isPastUnixSecs(now / 1000 + 60, now), false)
})

test('Unix seconds format with their own date', () => {
  // 2026-06-15 is mid-month, so the year survives any time zone.
  assert.match(fmtUnixSecs(1781524800), /2026/)
  assert.doesNotMatch(fmtUnixSecs(1781524800), /1970/)
})

test('the shift in progress is the one on the local clock', () => {
  const at = (iso: string) => currentShift(Date.parse(iso))
  const secs = (iso: string) => Date.parse(iso) / 1000
  // Midnight UTC is 07:00 in Jakarta: a morning shift there, a night shift in UTC.
  assert.deepEqual(at('2026-05-04T07:00:00+07:00'), {
    shift_date: '2026-05-04', shift_period: 'morning',
    from: secs('2026-05-04T06:00:00+07:00'), to: secs('2026-05-04T14:00:00+07:00'),
  })
  // After midnight it is still the night shift that started yesterday, also across a month.
  assert.deepEqual(at('2026-06-01T02:00:00+07:00'), {
    shift_date: '2026-05-31', shift_period: 'night',
    from: secs('2026-05-31T22:00:00+07:00'), to: secs('2026-06-01T06:00:00+07:00'),
  })
  for (let h = 0; h < 24; h++) {
    const ms = Date.parse('2026-05-04T00:00:00+07:00') + h * 3_600_000
    const s = currentShift(ms)
    assert.ok(s.from <= ms / 1000 && ms / 1000 < s.to, `${h}:00`)
  }
})
