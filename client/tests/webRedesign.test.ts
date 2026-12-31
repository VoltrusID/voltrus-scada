import { test } from 'node:test'
import assert from 'node:assert/strict'
import { fitTabs, MORE_WIDTH } from '../src/fitTabs.ts'
import { isOnOffTag, onOffKind } from '../src/tagKind.ts'
import { alarmAction, groupAlarms } from '../src/alarmGroups.ts'
import { defaultLayout } from '../src/defaultLayout.ts'
import type { Alarm, SensorConfig } from '../src/types.ts'

const W = [100, 100, 100, 100, 100]

test('screen tabs: all when they fit or before they are measured', () => {
  assert.equal(fitTabs(W, 0, 500, 5).size, 5)
  assert.equal(fitTabs([], 0, 300, 5).size, 5)
  assert.equal(fitTabs([0, 0, 0, 0, 0], 0, 300, 5).size, 5)
})

test('screen tabs: the open screen keeps its tab, the others stay in order', () => {
  assert.deepEqual([...fitTabs(W, 0, 300 + MORE_WIDTH, 5)].sort(), [0, 1, 2])
  assert.deepEqual([...fitTabs(W, 4, 300 + MORE_WIDTH, 5)].sort(), [0, 1, 4])
  assert.deepEqual([...fitTabs(W, 3, 50, 5)], [3])
  // No open screen (it was deleted): still nothing overflows.
  assert.deepEqual([...fitTabs(W, -1, 200 + MORE_WIDTH, 5)], [0, 1])
})

const tag = (o: Partial<SensorConfig> = {}): SensorConfig => ({ id: 1, name: 'Intake Pump P-101A', unit: '', min_val: 0, max_val: 1, decimals: 0, chart_type: 'sparkline', ...o } as SensorConfig)

test('only a unitless 0/1 whole-number tag on the default chart is on/off', () => {
  assert.ok(isOnOffTag(tag()))
  assert.ok(isOnOffTag(tag({ chart_type: '' })))
  assert.ok(!isOnOffTag(tag({ decimals: 3 })), 'a power factor')
  assert.ok(!isOnOffTag(tag({ unit: '%' })))
  assert.ok(!isOnOffTag(tag({ max_val: 100 })))
  assert.ok(!isOnOffTag(tag({ chart_type: 'gauge' })), 'a chart type someone picked')
})

test('what an on/off tag is comes from its name; a trip bit is never "running"', () => {
  assert.deepEqual(onOffKind('Intake Pump P-101B Trip'), { symbol: null, words: 'tripped' })
  assert.equal(onOffKind('Intake Pump P-101A').words, 'running')
  assert.equal(onOffKind('Coagulant Dosing Pump P-201').symbol, 'dosing_pump')
  assert.equal(onOffKind('Intake Valve XV-101').words, 'open')
  assert.equal(onOffKind('Rohwasserpumpe 1').symbol, 'pump')
  assert.equal(onOffKind('Katup masuk').words, 'open')
  assert.equal(onOffKind('进水泵').symbol, 'pump')
  assert.deepEqual(onOffKind('Filter F-301 Backwash'), { symbol: null, words: 'on' })
  assert.equal(onOffKind('Fanuc cell ready').symbol, null, 'only whole words count')
})

const alarm = (id: number, o: Partial<Alarm> = {}): Alarm => ({ id, source_key: 'a', source_name: 'A', severity: 'warning', priority: 'warning', value: 1, threshold: 1, message: '', triggered_at: 1000 + id, resolved_at: null, acknowledged_at: null, acknowledged_by: null, cooldown_until: null, shelved_until: null, shelved_reason: null, alarm_type: 'high', ...o })

test('repeats of one source take one row that knows them all', () => {
  const [g, ...rest] = groupAlarms([alarm(1), alarm(3), alarm(2)])
  assert.equal(rest.length, 0)
  assert.deepEqual([g.latest.id, g.since, [...g.ids].sort()], [3, 1001, [1, 2, 3]])
})

test('high and low, warning and critical, and acknowledged ones stay apart', () => {
  assert.equal(groupAlarms([alarm(1), alarm(2, { alarm_type: 'low' }), alarm(3, { severity: 'critical' }), alarm(4, { acknowledged_at: 5 })]).length, 4)
})

test('alarms waiting for someone come first, then critical, then the newest', () => {
  const order = groupAlarms([
    alarm(1, { source_key: 'acked-critical', severity: 'critical', acknowledged_at: 5 }),
    alarm(2, { source_key: 'old-warning' }), alarm(3, { source_key: 'new-warning' }),
    alarm(1, { source_key: 'critical', severity: 'critical' }),
  ]).map(g => g.latest.source_key)
  assert.deepEqual(order, ['critical', 'new-warning', 'old-warning', 'acked-critical'])
})

test('the operator action is read from the tag, and only real text', () => {
  assert.equal(alarmAction('{"alarm_action":" Start P-501B "}'), 'Start P-501B')
  for (const bad of [undefined, '', '{}', 'not json', '{"alarm_action":""}', '{"alarm_action":5}', 'null']) assert.equal(alarmAction(bad), null)
})

test('default cards: two on/off tiles share a chart card, a lone one takes a whole card', () => {
  const chart = (id: number) => tag({ id, max_val: 100 }), pump = (id: number) => tag({ id })
  const at = (l: ReturnType<typeof defaultLayout>) => l.map(i => [i.x, i.y, i.w])
  assert.deepEqual(at(defaultLayout([chart(1), chart(2), pump(3), pump(4), pump(5), pump(6), chart(7)], 'lg')), [[0, 0, 6], [6, 0, 6], [12, 0, 3], [15, 0, 3], [18, 0, 3], [21, 0, 3], [0, 4, 6]])
  assert.deepEqual(at(defaultLayout([pump(1), pump(2), pump(3), chart(4)], 'lg')), [[0, 0, 3], [3, 0, 3], [6, 0, 6], [12, 0, 6]])
  for (const bp of ['lg', 'md', 'sm', 'xs'] as const) {
    const cols = { lg: 24, md: 12, sm: 4, xs: 2 }[bp]
    for (const i of defaultLayout(Array.from({ length: 41 }, (_, n) => (n % 5 < 2 ? pump(n) : chart(n))), bp)) assert.ok(i.x + i.w <= cols, `${bp} ${i.i}`)
  }
})
