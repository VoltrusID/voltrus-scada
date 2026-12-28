import assert from 'node:assert/strict'
import { test } from 'node:test'
import { isRepeatSample, isSameReading, withStoredHistory } from '../src/liveSample.ts'
import type { SensorData } from '../src/types.ts'

const reading = (over: Partial<SensorData> = {}): SensorData => ({
  id: 1, key: 'flow', value: 12.5, warn: 80, crit: 90, source_type: 'modbus',
  status: 'normal', quality: 'good', ts_ms: 1_000, ...over,
})

test('the same sample sent again is a repeat', () => {
  assert.equal(isRepeatSample(reading(), reading()), true)
})

test('a new sample time, value, quality or status is news', () => {
  assert.equal(isRepeatSample(reading(), reading({ ts_ms: 2_000 })), false)
  assert.equal(isRepeatSample(reading(), reading({ value: 12.6 })), false)
  assert.equal(isRepeatSample(reading(), reading({ quality: 'uncertain_stale' })), false)
  assert.equal(isRepeatSample(reading(), reading({ status: 'warning' })), false)
})

test('nothing shown yet, or no sample time, is never a repeat', () => {
  assert.equal(isRepeatSample(undefined, reading()), false)
  assert.equal(isRepeatSample(reading({ ts_ms: undefined }), reading({ ts_ms: undefined })), false)
})

test('a NaN reading repeated is a repeat', () => {
  assert.equal(isRepeatSample(reading({ value: NaN }), reading({ value: NaN })), true)
})

test('a new sample of an unchanged tag looks the same on a card', () => {
  assert.equal(isSameReading(reading(), reading({ ts_ms: 2_000 })), true)
  assert.equal(isSameReading(reading({ value: NaN }), reading({ value: NaN, ts_ms: 2_000 })), true)
})

test('a new value, quality, status or simulated flag does not', () => {
  assert.equal(isSameReading(reading(), reading({ value: 12.6 })), false)
  assert.equal(isSameReading(reading(), reading({ quality: 'uncertain_stale' })), false)
  assert.equal(isSameReading(reading(), reading({ status: 'warning' })), false)
  assert.equal(isSameReading(reading(), reading({ simulated: true })), false)
})

test('stored history never replaces what the live stream already said', () => {
  // The device was off when the server started: the stream says so before the
  // history request answers with its last good value.
  const stored = { points: [{ ts: 1, value: 5 }, { ts: 2, value: 6 }], value: reading({ value: 6 }) }
  const offline = reading({ value: NaN, status: 'offline', quality: 'bad_comm_failure' })
  assert.equal(withStoredHistory(stored, { value: offline }, 10).value, offline)
  assert.equal(withStoredHistory(stored, {}, 10).value, stored.value)
  const live = { points: [{ ts: 2, value: 6 }, { ts: 3, value: 7 }], value: reading({ value: 7 }) }
  assert.deepEqual(withStoredHistory(stored, live, 2), { points: [{ ts: 2, value: 6 }, { ts: 3, value: 7 }], value: live.value })
})
