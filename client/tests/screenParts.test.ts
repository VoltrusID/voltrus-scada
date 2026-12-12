// Screen parts (docs/screen-format.md): value formats, points, screen
// settings, the editor model's handling of both, click actions, sliders and
// the animation transform. Pure modules only; the drawing and the runtime are
// covered in tests/flow/screenParts.test.tsx.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { formatValue, hasConversion } from '../src/scada2/format.ts'
import {
  dashArray, displayText, fillClip, formatPoints, parsePoints, pointsBounds, pointsOf, scalePoints, PART_PRESETS, PRESET_MAP,
  SHAPE_KINDS, ANIMATION_PROPS,
} from '../src/scada2/parts.ts'
import {
  DEFAULT_SCREEN, SCREEN_ROW_ID, isDefaultScreen, screenRow, screenSettings, settingsOfRow, stageScale, stageSize, stageWidgets,
} from '../src/scada2/screen.ts'
import {
  actionErrors, actionRefs, actionsOf, checkEntry, momentaryOf, renameActionRefs, sliderOf, sliderOffset, sliderValue, writeValue, writes,
  type Action,
} from '../src/scada2/actions.ts'
import { blinkOf, blinkPeriod, motionOf, partRotation } from '../src/scada2/animation.ts'
import { applyEdit, emptyHistory, historyReducer, marqueeSelect, screenEdit, type Doc } from '../src/designer/model.ts'
import { loadLayoutFromAPI, saveLayoutToAPI } from '../src/scada2/engine/layout.ts'
import { applyBindings, COMMON_PROPS, withBinding } from '../src/designer/bindings.ts'
import { compile, safeEvaluate, ExprError } from '../src/designer/expr.ts'

const part = (id: string, type: string, x: number, y: number, width: number, height: number, config: Record<string, any> = {}) =>
  ({ id, type: type as any, sensorId: null, sensorIds: [], x, y, width, height, config })

// ── Formats ──

test('value formats: printf subset with flags, width and precision', () => {
  assert.equal(formatValue('%.1f m³/h', 12.345), '12.3 m³/h')
  assert.equal(formatValue('%05d', 42), '00042')
  assert.equal(formatValue('%5d|', 42), '   42|')
  assert.equal(formatValue('%-5d|', 42), '42   |')
  assert.equal(formatValue('%+.2f', 3), '+3.00')
  assert.equal(formatValue('%x %X %#x', 255), 'ff FF 0xff')
  assert.equal(formatValue('%o %b', 8), '10 1000')
  assert.equal(formatValue('%.2e', 12345), '1.23e+04')
  assert.equal(formatValue('%g', 0.000012), '0.000012')
  assert.equal(formatValue('%s', 'Run'), 'Run')
  assert.equal(formatValue('%.0f %%', 99.6), '100 %')
  assert.equal(formatValue('%d', -2.5), '-3')
  assert.equal(formatValue('%08.2f', -3.14159), '-0003.14')
  // Text where a number is wanted gives nothing; numeric text is read as a number.
  assert.equal(formatValue('%d', 'abc'), '')
  assert.equal(formatValue('%.1f', '7.25'), '7.3')
  assert.equal(formatValue('%d', true), '1')
  assert.equal(formatValue('no conversion', 5), 'no conversion')
  assert.equal(hasConversion('%.1f'), true)
  assert.equal(hasConversion('100 %%'), false)
})

test('the format() expression function and the text part', () => {
  const read = (r: string) => (r === 'p/flow' ? 12.345 : null)
  const c = compile('format("%.2f m³/h", {p/flow})')
  assert.ok(!(c instanceof ExprError))
  assert.equal(safeEvaluate(c as any, read), '12.35 m³/h')
  assert.equal(safeEvaluate(compile('format("%d", {p/none})') as any, read), '')
  assert.ok(compile('format(1)') instanceof ExprError)
  assert.equal(displayText({ text: 'Pump', value: 3.14159, format: '%.2f bar' }), '3.14 bar')
  assert.equal(displayText({ text: 'Pump', value: '' }), 'Pump')
  assert.equal(displayText({ text: 'Pump' }), 'Pump')
  assert.equal(displayText({ value: 'OPEN' }), 'OPEN')
})

test('a bound value keeps its number type (any), so a format can work on it', () => {
  const config = withBinding({ text: 'x', format: '%05.1f' }, 'value', { kind: 'tag', tag: 'p/flow' })
  const out = applyBindings(config, r => (r === 'p/flow' ? 7.25 : null), { value: 'any' })
  assert.equal(out.value, 7.25)
  assert.equal(displayText(out), '007.3')
})

// ── Points and shapes ──

test('points parse, format, scale and bound', () => {
  assert.deepEqual(parsePoints('0,0 10,5;20.5,-3\n4,4'), [[0, 0], [10, 5], [20.5, -3], [4, 4]])
  assert.equal(parsePoints('0,0 x'), null)
  assert.deepEqual(parsePoints(''), [])
  assert.equal(formatPoints([[1, 2], [3, 4]]), '1,2 3,4')
  assert.deepEqual(pointsOf({ points: [[0, 0], [1], 'x', [2, NaN], [3, 4]] }), [[0, 0], [3, 4]])
  assert.deepEqual(scalePoints([[0, 0], [100, 50]], { width: 100, height: 50 }, { width: 50, height: 100 }), [[0, 0], [50, 100]])
  assert.deepEqual(pointsBounds([[5, 5], [10, 2], [7, 9]]), { x: 5, y: 2, width: 5, height: 7 })
})

test('dashes follow the line width; percent fill clips from the chosen side', () => {
  assert.equal(dashArray('solid', 2), undefined)
  assert.equal(dashArray('dash', 2), '12 6')
  assert.equal(dashArray('dot', 1), '1 2')
  assert.deepEqual(fillClip(25, 'up', 100, 200), { x: 0, y: 150, width: 100, height: 50 })
  assert.deepEqual(fillClip(25, 'down', 100, 200), { x: 0, y: 0, width: 100, height: 50 })
  assert.deepEqual(fillClip(50, 'right', 100, 200), { x: 0, y: 0, width: 50, height: 200 })
  assert.deepEqual(fillClip(50, 'left', 100, 200), { x: 50, y: 0, width: 50, height: 200 })
  assert.deepEqual(fillClip(150, 'up', 10, 10), { x: 0, y: 0, width: 10, height: 10 })
  assert.deepEqual(fillClip(undefined, 'up', 10, 10), { x: 0, y: 0, width: 10, height: 10 })
})

test('every palette preset is a known part with a valid shape', () => {
  for (const p of PART_PRESETS) {
    assert.ok(['shape', 'text', 'image'].includes(p.type), p.key)
    if (p.type === 'shape') assert.ok((SHAPE_KINDS as readonly string[]).includes(p.config.shape), p.key)
    assert.equal(PRESET_MAP[p.key], p)
  }
})

test('resizing a point shape scales its points (one undo step); a patch with points keeps them', () => {
  const d: Doc = { widgets: [part('l', 'shape', 0, 0, 100, 20, { shape: 'polyline', points: [[0, 0], [100, 20]] })], connections: [] }
  const resized = applyEdit(d, { type: 'patch', patches: { l: { width: 200, height: 40 } } })
  assert.deepEqual(resized.widgets[0].config.points, [[0, 0], [200, 40]])
  const own = applyEdit(d, { type: 'patch', patches: { l: { width: 200, config: { points: [[1, 1], [2, 2]] } } } })
  assert.deepEqual(own.widgets[0].config.points, [[1, 1], [2, 2]])
  // A move does not touch the points.
  const moved = applyEdit(d, { type: 'patch', patches: { l: { x: 50 } } })
  assert.equal(moved.widgets[0].config.points, d.widgets[0].config.points)
})

// ── Screen settings ──

test('a screen without a settings row is a 1920 × 1080 replace screen', () => {
  assert.deepEqual(screenSettings([]), DEFAULT_SCREEN)
  assert.deepEqual(stageSize([part('a', 'shape', 0, 0, 10, 10)]), { w: 1920, h: 1080 })
  assert.ok(isDefaultScreen(DEFAULT_SCREEN))
})

test('settings round-trip through their row; unknown values fall back', () => {
  const s = { ...DEFAULT_SCREEN, kind: 'popup' as const, x: 400, y: 200, width: 640, height: 480, modal: true, title: 'Pump P-101', background: '#e8eaed', scale: 'stretch' as const }
  const row = screenRow(s)
  assert.equal(row.id, SCREEN_ROW_ID)
  assert.equal(row.type, 'screen')
  assert.deepEqual(row.config, { kind: 'popup', modal: true, title: 'Pump P-101', background: '#e8eaed', scale: 'stretch' })
  assert.deepEqual(settingsOfRow(row), s)
  const odd = settingsOfRow({ x: 1.6, y: 0, width: 99999, height: 1, config: { kind: 'window', scale: 'zoom', modal: 'yes' } })
  assert.equal(odd.kind, 'replace')
  assert.equal(odd.scale, 'fit')
  assert.equal(odd.modal, false)
  assert.equal(odd.x, 2)
  assert.equal(odd.width, 7680)
  assert.equal(odd.height, 40)
})

test('the settings row is never a part: not drawn, not marquee-selected', () => {
  const ws = [screenRow({ ...DEFAULT_SCREEN, width: 800, height: 600 }), part('a', 'shape', 10, 10, 50, 50)]
  assert.deepEqual(stageWidgets(ws).map(w => w.id), ['a'])
  assert.deepEqual(marqueeSelect({ widgets: ws, connections: [] }, { x: 0, y: 0, width: 800, height: 600 }), ['a'])
  assert.deepEqual(stageSize(ws), { w: 800, h: 600 })
})

test('screen settings edits are undoable steps: the row is added, then patched, then the change undone', () => {
  let h = historyReducer(emptyHistory, { type: 'load', doc: { widgets: [part('a', 'text', 0, 0, 10, 10)], connections: [] } })
  h = historyReducer(h, { type: 'edit', edit: screenEdit(h.present, { kind: 'popup', width: 640, height: 480 })! })
  assert.equal(screenSettings(h.present.widgets).kind, 'popup')
  assert.equal(h.present.widgets.length, 2)
  h = historyReducer(h, { type: 'edit', edit: screenEdit(h.present, { modal: true, title: 'Valve' })! })
  assert.equal(screenSettings(h.present.widgets).modal, true)
  h = historyReducer(h, { type: 'edit', edit: screenEdit(h.present, { title: '' })! })
  assert.equal(h.present.widgets.find(w => w.id === SCREEN_ROW_ID)!.config.title, undefined)
  h = historyReducer(h, { type: 'undo' })
  assert.equal(screenSettings(h.present.widgets).title, 'Valve')
  h = historyReducer(historyReducer(h, { type: 'undo' }), { type: 'undo' })
  assert.equal(h.present.widgets.length, 1)
})

test('parts and the settings row survive save and load unchanged', () => {
  const doc: Doc = {
    widgets: [
      part('t1', 'shape', 100, 100, 200, 300, { shape: 'rect', fill: '#ccc', stroke: '#333', strokeWidth: 2, dash: 'dash',
        bindings: { fillPercent: { kind: 'tag', tag: 'p/level' } }, actions: [{ do: 'open', screen: 'pump', as: 'popup' }] }),
      part('l1', 'shape', 300, 250, 100, 10, { shape: 'line', points: [[0, 5], [100, 5]] }),
      part('x1', 'text', 100, 420, 200, 30, { text: 'Tank', value: '', format: '%.1f %%', fontFamily: 'Tahoma', fontWeight: 'bold', rotation: 90 }),
      part('i1', 'image', 400, 100, 64, 64, { image: 'a'.repeat(64), fit: 'contain', smooth: false }),
      screenRow({ ...DEFAULT_SCREEN, width: 1280, height: 720 }),
    ],
    connections: [],
  }
  const rows = saveLayoutToAPI(doc, w => w.type)
  assert.equal(rows.equipment.find(r => r.equipment_id === 'x1')!.rotation, 90)
  const back = loadLayoutFromAPI(rows.equipment, rows.connections)
  assert.deepEqual(back.widgets.map(w => w.id), doc.widgets.map(w => w.id))
  assert.deepEqual(back.widgets.map(w => w.config), doc.widgets.map(w => w.config))
  assert.deepEqual(saveLayoutToAPI(back, w => w.type), rows)
})

test('runtime scaling: fit keeps the aspect, stretch fills, none is 1:1', () => {
  assert.deepEqual(stageScale('fit', 1000, 1000, 2000, 1000), { sx: 0.5, sy: 0.5 })
  assert.deepEqual(stageScale('stretch', 1000, 1000, 2000, 1000), { sx: 0.5, sy: 1 })
  assert.deepEqual(stageScale('none', 1000, 1000, 2000, 1000), { sx: 1, sy: 1 })
  assert.deepEqual(stageScale('fit', 0, 0, 2000, 1000), { sx: 1, sy: 1 })
})

// ── Actions ──

test('actions are read defensively and say whether they write', () => {
  const cfg = { actions: [{ do: 'open', screen: 's' }, { do: 'explode' }, null, 'x', { do: 'write', tag: 'p/run', mode: 'momentary' }] }
  const a = actionsOf(cfg)
  assert.deepEqual(a.map(x => x.do), ['open', 'write'])
  assert.equal(writes(a), true)
  assert.equal(writes([a[0]]), false)
  assert.equal(momentaryOf(a).length, 1)
  assert.deepEqual(actionsOf({}), [])
  assert.deepEqual(actionsOf({ actions: 'x' }), [])
})

test('write values per mode', () => {
  const w = (mode: any, value?: number): Extract<Action, { do: 'write' }> => ({ do: 'write', tag: 'p/x', mode, value })
  assert.equal(writeValue(w('set'), 0), 1)
  assert.equal(writeValue(w('set', 5), 0), 5)
  assert.equal(writeValue(w('reset', 5), 7), 0)
  assert.equal(writeValue(w('value', 42), 0), 42)
  assert.equal(writeValue(w('value'), 0), null)
  assert.equal(writeValue(w('toggle'), 0), 1)
  assert.equal(writeValue(w('toggle'), 1), 0)
  assert.equal(writeValue(w('toggle'), null), null)
  assert.equal(writeValue(w('momentary'), null, true), 1)
  assert.equal(writeValue(w('momentary', 3), null, false), 0)
})

test('number entry honours limits and decimals', () => {
  const a: Extract<Action, { do: 'input' }> = { do: 'input', tag: 'p/sp', min: 0, max: 100, decimals: 1 }
  assert.deepEqual(checkEntry(a, '42.26'), { value: 42.3 })
  assert.deepEqual(checkEntry(a, '42,5'), { value: 42.5 })
  assert.ok('error' in checkEntry(a, '101'))
  assert.ok('error' in checkEntry(a, '-1'))
  assert.ok('error' in checkEntry(a, 'abc'))
  assert.ok('error' in checkEntry(a, ' '))
  assert.deepEqual(checkEntry({ do: 'input', tag: 'x' }, '1e3'), { value: 1000 })
})

test('action problems name what is missing or unknown', () => {
  const known = { tags: new Set(['p/run']), screens: new Set(['pump']), scripts: new Set(['reset']) }
  assert.deepEqual(actionErrors({ do: 'open', screen: 'pump' }, known), [])
  assert.deepEqual(actionErrors({ do: 'open', screen: '' }, known), ['Pick a screen'])
  assert.deepEqual(actionErrors({ do: 'toggle', screen: 'gone' }, known), ['Unknown screen gone'])
  assert.deepEqual(actionErrors({ do: 'close' }, known), [])
  assert.deepEqual(actionErrors({ do: 'write', tag: 'p/nope', mode: 'set' }, known), ['Unknown tag p/nope'])
  assert.deepEqual(actionErrors({ do: 'write', tag: 'p/run', mode: 'value' }, known), ['Give the value to write'])
  assert.deepEqual(actionErrors({ do: 'input', tag: 'p/run', min: 5, max: 1 }, known), ['Min is above max'])
  assert.deepEqual(actionErrors({ do: 'script', script: 'other' }, known), ['Unknown script other'])
})

test('action and slider refs are listed and renamed together', () => {
  const cfg = { actions: [{ do: 'write', tag: 'p/run', mode: 'set' }, { do: 'input', tag: 'p/sp' }, { do: 'open', screen: 's' }], slider: { tag: 'p/pos', axis: 'x', min: 0, max: 10, travel: 100 } }
  assert.deepEqual(actionRefs(cfg).sort(), ['p/pos', 'p/run', 'p/sp'])
  const out = renameActionRefs(cfg, r => (r === 'p/run' ? 'q/run' : r === 'p/pos' ? 'q/pos' : null))
  assert.deepEqual(actionRefs(out).sort(), ['p/sp', 'q/pos', 'q/run'])
  assert.equal(renameActionRefs(cfg, () => null), cfg)
})

test('slider maps values to pixels and back, clamped', () => {
  assert.equal(sliderOf({ slider: { tag: '' } }), null)
  assert.equal(sliderOf({ slider: { tag: 'p/x', min: 5, max: 5 } }), null)
  const s = sliderOf({ slider: { tag: 'p/x', axis: 'y', min: 0, max: 50, travel: -200 } })!
  assert.equal(s.axis, 'y')
  assert.equal(sliderOffset(s, 25), -100)
  assert.equal(sliderOffset(s, 100), -200)
  assert.equal(sliderOffset(s, null), 0)
  assert.equal(sliderValue(s, -50), 12.5)
  assert.equal(sliderValue(s, 40), 0)
})

// ── Animation ──

test('animation transform: move, size and rotate around an origin', () => {
  assert.deepEqual(motionOf({}), {})
  assert.deepEqual(motionOf({ offsetX: 10, offsetY: -5 }), { transform: 'translate(10px, -5px)', transformOrigin: '50% 50%' })
  assert.deepEqual(motionOf({ scaleY: 0.5, originY: 1 }), { transform: 'scale(1, 0.5)', transformOrigin: '50% 100%' })
  assert.deepEqual(motionOf({ rotateBy: 45, originX: 0, originY: 0 }), { transform: 'rotate(45deg)', transformOrigin: '0% 0%' })
  assert.equal(motionOf({ offsetX: 1 }, 4, 2).transform, 'translate(5px, 2px)')
  assert.deepEqual(motionOf({ scaleX: -3 }), { transform: 'scale(0, 1)', transformOrigin: '50% 50%' })
})

test('blink: flash by default, colours when a shape or text has blink colours', () => {
  assert.equal(blinkOf('shape', { blink: false, blinkFill: '#f00' }), 'none')
  assert.equal(blinkOf('shape', { blink: true }), 'flash')
  assert.equal(blinkOf('shape', { blink: true, blinkFill: '#f00' }), 'colours')
  assert.equal(blinkOf('text', { blink: true, blinkColor: '#f00' }), 'colours')
  assert.equal(blinkOf('gauge', { blink: true, blinkFill: '#f00' }), 'flash')
  assert.equal(blinkPeriod({ blinkSpeed: 'fast' }), 500)
  assert.equal(blinkPeriod({}), 1000)
  assert.equal(partRotation('text', { rotation: 90 }), 90)
  assert.equal(partRotation('symbol', { rotation: 90 }), 0)
})

test('animation properties are common to every widget and bindable', () => {
  for (const f of ANIMATION_PROPS) assert.ok(COMMON_PROPS.some(c => c.key === f.key), f.key)
  const cfg = withBinding({}, 'blink', { kind: 'expr', expr: '{p/fault} > 0' })
  assert.equal(applyBindings(cfg, () => 1, { blink: 'boolean' }).blink, true)
  assert.equal(applyBindings(cfg, () => 0, { blink: 'boolean' }).blink, false)
})
