import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { limitBands, niceTicks, scaleFigure, SERIES_COLORS, tagLimits, tagScale } from '../src/tagScale.ts'
import type { SensorConfig, SensorData } from '../src/types.ts'

const tag = (o: Partial<SensorConfig> = {}) => ({ id: 1, name: 'T', unit: 'm', min_val: 0, max_val: 100, warn_val: 0, crit_val: 0, decimals: 1, source_config: '{}', ...o }) as SensorConfig
const reading = (value: number, status = 'normal') => ({ id: 1, value, status, ts_ms: 1 }) as unknown as SensorData

test('limits count by the server\'s rule: 0 is unset unless the flag says otherwise', () => {
  assert.deepEqual(tagLimits(tag()), { highWarn: null, highCrit: null, lowWarn: null, lowCrit: null })
  assert.equal(tagLimits(tag({ warn_val: 80 })).highWarn, 80)
  assert.equal(tagLimits(tag({ warn_val: 80, source_config: '{"warn_enabled":false}' })).highWarn, null)
  assert.equal(tagLimits(tag({ warn_val: 0, source_config: '{"warn_enabled":true}' })).highWarn, 0)
  assert.equal(tagLimits(tag({ crit_val: -5 })).highCrit, null)
  assert.equal(tagLimits(tag({ source_config: '{"low_warn":0,"low_crit":-5}' })).lowWarn, 0)
  assert.equal(tagLimits(tag({ source_config: 'broken' })).lowWarn, null)
})

test('a tag without limits has no bands and is not drawn in an alarm colour', () => {
  assert.deepEqual(tagScale(tag(), reading(50)).bands, [])
  assert.equal(tagScale(tag(), reading(99)).color, 'var(--ok)')
})

test('the colour is the alarm state the server gave, low alarms too', () => {
  const low = tag({ source_config: '{"low_warn":25,"low_crit":15}' })
  assert.equal(tagScale(low, reading(20, 'warning')).color, 'var(--warn)')
  assert.equal(tagScale(low, reading(10, 'critical')).color, 'var(--crit)')
  // Inside its on delay the value is past the limit and not in alarm yet.
  assert.equal(tagScale(tag({ warn_val: 80 }), reading(85)).color, 'var(--ok)')
})

test('bands cover what is outside the limits, at both ends', () => {
  const l = tagLimits(tag({ warn_val: 80, crit_val: 90, source_config: '{"low_warn":25,"low_crit":15}' }))
  assert.deepEqual(limitBands(0, 100, l), [
    { from: 0, to: 0.15, level: 'crit' }, { from: 0.15, to: 0.25, level: 'warn' },
    { from: 0.8, to: 0.9, level: 'warn' }, { from: 0.9, to: 1, level: 'crit' },
  ])
  // Limits outside the scale leave nothing to draw; a warning without a critical limit runs to the end.
  assert.deepEqual(limitBands(0, 100, tagLimits(tag({ warn_val: 150, crit_val: 200 }))), [])
  assert.deepEqual(limitBands(0, 100, tagLimits(tag({ warn_val: 80 }))), [{ from: 0.8, to: 1, level: 'warn' }])
})

test('no reading: a dash and no arc, never a stand-in zero', () => {
  for (const d of [undefined, { id: 1, value: 5, status: 'offline', ts_ms: 1 } as unknown as SensorData]) {
    const s = tagScale(tag(), d)
    assert.deepEqual([s.text, s.hasValue, s.pct], ['—', false, 0])
  }
})

test('axis figures are round and all different', () => {
  assert.deepEqual(niceTicks(6, 9).map(t => t.label), ['6', '7', '8', '9'])
  assert.deepEqual(niceTicks(0, 1).map(t => t.label), ['0.0', '0.2', '0.4', '0.6', '0.8', '1.0'])
  assert.deepEqual(niceTicks(0, 3000).map(t => t.label), ['0', '1000', '2000', '3000'])
  for (const [a, b] of [[0, 4], [0.7, 1], [-50, 150], [360, 440], [0, 0.003], [0, 1e7], [-7, -2]]) {
    const labels = niceTicks(a, b).map(t => t.label)
    assert.ok(labels.length >= 3 && labels.length <= 7, `${a}..${b}: ${labels}`)
    assert.equal(new Set(labels).size, labels.length, `${a}..${b}: ${labels}`)
  }
  assert.deepEqual(niceTicks(5, 5), [])
  assert.deepEqual([scaleFigure(0), scaleFigure(7.5), scaleFigure(10_000_000)], ['0', '7.5', '10 M'])
})

test('lines of a chart with several tags never share a colour', () => {
  const css = readFileSync(new URL('../src/index.css', import.meta.url), 'utf8')
  for (const theme of ['[data-theme="dark"]', '[data-theme="light"]']) {
    const block = css.slice(css.indexOf(theme), css.indexOf('\n}', css.indexOf(theme)))
    const colors = SERIES_COLORS.map(c => block.match(new RegExp(`${c.slice(4, -1)}: (#\\w+)`))?.[1])
    assert.ok(colors.every(Boolean), theme)
    assert.equal(new Set(colors).size, colors.length, theme)
    for (const name of ['--warn', '--crit']) assert.ok(!colors.includes(block.match(new RegExp(`${name}: (#\\w+)`))?.[1]), `${theme} ${name}`)
  }
})
