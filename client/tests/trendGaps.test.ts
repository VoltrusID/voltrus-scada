// Charts placed history evenly from its start and mean interval, so an outage moved every
// sample around it, and the line was drawn straight across it.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { LineData, Time } from 'lightweight-charts'
import { chartSeries, gapsAfter, normalSilenceMs, pathWithGaps, splitAtGaps } from '../src/trendGaps.ts'
import { expandCompactData } from '../src/utils.ts'

const every = (from: number, to: number, step: number) =>
  Array.from({ length: Math.floor((to - from) / step) + 1 }, (_, i) => from + i * step)
const line = (secs: number[]): LineData<Time>[] => secs.map(t => ({ time: t as Time, value: 1 }))
const tag = (source_type: string, cfg: object = {}) => ({ source_type, source_config: JSON.stringify(cfg) })

test('history points are at the times the server gives', () => {
  const s = { values: [1, 2, 3], start: 1000, interval: 4000, count: 3 }
  assert.deepEqual(expandCompactData({ a: { ...s, times: [1000, 2000, 9000] } }).a.map(p => p.ts), [1000, 2000, 9000])
  // An older server sends no times.
  assert.deepEqual(expandCompactData({ a: s }).a.map(p => p.ts), [1000, 5000, 9000])
})

test('an outage is a gap, late polls and coarse old history are not', () => {
  const ms = [...every(0, 60, 5), ...every(660, 720, 5)].map(t => t * 1000)
  assert.deepEqual([...gapsAfter(ms)], [12])
  assert.deepEqual([...gapsAfter([0, 1000, 2000, 10_000, 11_000])], [], 'under ten seconds')
  // Daily rows, then hourly ones: only the seam may show.
  const day = 86_400_000, hour = 3_600_000
  const old = [...every(0, 5 * day, day), ...every(5 * day + hour, 7 * day, hour)]
  assert.deepEqual([...gapsAfter(old)], [4])
})

test('a tag stored on change is only empty when its heartbeat is missed', () => {
  assert.equal(normalSilenceMs(tag('modbus')), 0)
  assert.equal(normalSilenceMs(tag('opcua')), Infinity)
  assert.equal(normalSilenceMs(tag('modbus', { history_deadband: 0.5 })), Infinity)
  const heartbeat = normalSilenceMs(tag('opcua', { history_deadband: 0, history_max_interval_secs: 300 }))
  assert.equal(heartbeat, 300_000)
  assert.equal(normalSilenceMs({ source_type: 'modbus', source_config: 'not json' }), 0)
  const times = (gap: number) => [0, 5, 10, 10 + gap, 15 + gap].map(t => t * 1000)
  assert.equal(gapsAfter(times(3600), Infinity).size, 0)
  assert.equal(gapsAfter(times(300), heartbeat).size, 0)
  assert.equal(gapsAfter(times(600), heartbeat).size, 1)
})

test('the chart gets blank times for an outage and no line across it', () => {
  const s = chartSeries(line([0, 10, 20, 100, 110]))
  assert.deepEqual(s.data.map(p => p.time), [0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110])
  assert.deepEqual(s.data.filter(p => 'color' in p), [{ time: 20, value: 1, color: 'transparent' }])
  assert.equal(s.uneven, true)
  assert.deepEqual(s.lone, [])
})

test('even series are left as they are, and blanks are limited', () => {
  const even = line(every(0, 100, 10))
  assert.deepEqual(chartSeries(even), { data: even, uneven: false, lone: [] })
  const long = chartSeries(line([0, 1, 2, 3, 86_400, 86_401]))
  assert.ok(long.data.length < 2100, String(long.data.length))
  const times = long.data.map(p => p.time as number)
  assert.ok(times.every((t, i) => i === 0 || t > times[i - 1]), 'ascending')
})

test('a sample alone between two gaps is still drawn', () => {
  const secs = [0, 5, 10, 500, 1000, 1005, 1010]
  assert.deepEqual(chartSeries(line(secs)).lone.map(p => p.time), [500])
  const pts = secs.map(t => ({ t }))
  assert.equal(
    pathWithGaps(pts, gapsAfter(secs.map(t => t * 1000)), p => p.t, () => 0),
    'M0.0 0.0 L5.0 0.0 L10.0 0.0 M500.0 0.0 h0 M1000.0 0.0 L1005.0 0.0 L1010.0 0.0',
  )
  assert.deepEqual(splitAtGaps([1, 2, 3], new Set()), [[1, 2, 3]])
  assert.deepEqual(splitAtGaps([], new Set()), [])
})
