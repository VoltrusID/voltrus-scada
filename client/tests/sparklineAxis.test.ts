// The power-factor card of an InTouch import drew its 0.97 on a -1.1..2.9 axis:
// the sparkline padded every tag by 2 units whatever its range.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { axisDecimals, sparklineAxis } from '../src/sparklineAxis.ts'

test('a 0–1 power factor gets an axis close to its value', () => {
  const a = sparklineAxis(0.96, 0.98, 0, 1)
  assert.ok(a.yMin > 0.8 && a.yMin < 0.96, `${a.yMin}`)
  assert.ok(a.yMax > 0.98 && a.yMax < 1.1, `${a.yMax}`)
  assert.equal(a.decimals, 2)
})

test('a flat power factor still gets a visible span', () => {
  const a = sparklineAxis(0.97, 0.97, 0, 1)
  assert.ok(a.yMax - a.yMin >= 0.1 - 1e-9)
  assert.ok(a.yMin > 0.85 && a.yMax < 1.1)
})

test('wide ranges and tags without a range keep the 2-unit headroom', () => {
  assert.deepEqual(sparklineAxis(229, 231, 0, 300), { yMin: 227, yMax: 233, decimals: 1 })
  assert.deepEqual(sparklineAxis(50, 50), { yMin: 48, yMax: 52, decimals: 1 })
  assert.deepEqual(sparklineAxis(50, 50, 10, 10), { yMin: 48, yMax: 52, decimals: 1 })
})

test('axis label decimals follow the step', () => {
  assert.equal(axisDecimals(25), 1)
  assert.equal(axisDecimals(0.1), 1)
  assert.equal(axisDecimals(0.025), 2)
  assert.equal(axisDecimals(0.01), 2)
  assert.equal(axisDecimals(0.0001), 4)
  assert.equal(axisDecimals(0), 1)
})
