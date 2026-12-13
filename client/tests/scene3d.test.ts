// 3D screens (scada2/scene3d.ts, docs/screen-format.md#3d-screens): reading
// the rows into a scene, the live state of models and pipes through bindings,
// the checks, and the three industry templates' 3D layouts.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import {
  MODEL_KINDS, frameCamera, isSceneLayout, kpiLive, modelLive, pipeLive, sceneLink, sceneOf, sceneRowErrors, type SceneRow,
} from '../src/scada2/scene3d.ts'

const row = (id: string, type: string, config: Record<string, any>, extra: Partial<SceneRow> = {}): SceneRow => ({
  id, type, sensorId: null, sensorIds: [], x: 0, y: 0, width: 1, height: 1, config, ...extra,
})
const screenRow = (config: Record<string, any>) => row('__screen', 'screen', config, { width: 1920, height: 1080 })

test('a screen is 3D when its settings row says view 3d', () => {
  assert.equal(isSceneLayout([screenRow({ kind: 'replace', view: '3d' })]), true)
  assert.equal(isSceneLayout([screenRow({ kind: 'replace' })]), false)
  assert.equal(isSceneLayout([row('a', 'shape', {})]), false)
})

test('a 2D screen links to its place in a 3D screen', () => {
  assert.deepEqual(sceneLink([screenRow({ scene3d: { screen: 'plant_3d', area: 'mixing' } })]), { screen: 'plant_3d', area: 'mixing' })
  assert.deepEqual(sceneLink([screenRow({ scene3d: { screen: 'plant_3d' } })]), { screen: 'plant_3d', area: '' })
  assert.equal(sceneLink([screenRow({ scene3d: { area: 'x' } })]), null)
  assert.equal(sceneLink([]), null)
})

test('rows become models, pipes, areas and key figures in metres', () => {
  const s = sceneOf([
    screenRow({ view: '3d', title: 'Line 1', camera: { pos: [1, 2, 3], target: [0, 0, 0] }, screen: 'overview' }),
    row('tk1', 'model3d', { model: 'tank', h: 6, elev: 1, rot: 90 }, { x: 4, y: -2, width: 3, height: 3 }),
    row('odd', 'model3d', { model: 'spaceship' }, { x: 10, y: 0, width: 2, height: 2 }),
    row('p1', 'pipe3d', { points: [[0, 1, 0], [4, 1, 0], [4, 1, 3]], size: 0.2, color: '#123456' }),
    row('bad', 'pipe3d', { points: [[0, 1, 0]] }),
    row('a1', 'area3d', { title: 'Tanks', screen: 'tanks' }, { x: 5, y: 0, width: 12, height: 8 }),
    row('k1', 'kpi3d', { label: 'Flow' }),
    row('t', 'text', {}),
  ], 'fallback')
  assert.equal(s.title, 'Line 1')
  assert.deepEqual(s.camera, { pos: [1, 2, 3], target: [0, 0, 0] })
  assert.equal(s.screen, 'overview')
  assert.equal(s.models.length, 2)
  const tk = s.models[0]
  assert.deepEqual([tk.kind, tk.x, tk.z, tk.w, tk.d, tk.h, tk.elev], ['tank', 4, -2, 3, 3, 6, 1])
  assert.ok(Math.abs(tk.rot - Math.PI / 2) < 1e-9)
  assert.equal(s.models[1].kind, 'box', 'an unknown model is drawn as a box')
  assert.equal(s.pipes.length, 1, 'a pipe needs two points')
  assert.equal(s.pipes[0].color, '#123456')
  assert.equal(s.areas[0].screen, 'tanks')
  assert.ok(s.areas[0].camera.pos[1] > 0, 'an area without a camera gets one framing it')
  assert.equal(s.kpis.length, 1)
  assert.ok(s.bounds.sx >= 12)
})

test('models without a height get one for their kind', () => {
  const s = sceneOf([row('c', 'model3d', { model: 'column' }, { width: 3, height: 3 }), row('p', 'model3d', { model: 'pump' }, { width: 2, height: 1 })])
  assert.ok(s.models[0].h >= 8)
  assert.ok(s.models[1].h < 1.5)
})

test('live state comes from the bindings, the alarm from the row tags', () => {
  const vals: Record<string, number> = { 'd/lt': 64, 'd/run': 1, 'd/trip': 0, 'd/tt': 71.234 }
  const read = (r: string) => vals[r] ?? null
  const r = row('cr', 'model3d', {
    model: 'crystalliser', label: 'CR-1', format: '%.1f °C',
    bindings: {
      level: { kind: 'tag', tag: 'd/lt' },
      state: { kind: 'expr', expr: '{d/trip} > 0 ? "fault" : ({d/run} > 0 ? "running" : "stopped")' },
      value: { kind: 'tag', tag: 'd/tt' },
      value2: { kind: 'map', expr: '{d/run}', cases: [{ op: '==', v: 1, out: 'Cool 1' }], else: 'Idle' },
    },
  }, { sensorIds: [11, 12] })
  let live = modelLive(r, read, () => 'ok')
  assert.equal(live.state, 'running')
  assert.equal(live.level, 0.64)
  assert.equal(live.value, '71.2 °C')
  assert.equal(live.value2, 'Cool 1')
  assert.equal(live.alarm, null)
  assert.equal(modelLive(r, read, id => (id === 12 ? 'warn' : 'ok')).alarm, 'warn')
  assert.equal(modelLive(r, read, id => (id === 11 ? 'crit' : 'warn')).alarm, 'crit')
  vals['d/trip'] = 1
  live = modelLive(r, read)
  assert.equal(live.state, 'fault')
  // A tag with no value yet: no level, state unknown (stale), not an error.
  const none = modelLive(r, () => null)
  assert.equal(none.level, null)
  assert.equal(none.state, 'stale')
  assert.equal(none.value, '')
})

test('levels are clamped and a bound visible hides a model', () => {
  const r = row('t', 'model3d', { bindings: { level: { kind: 'expr', expr: '140' }, visible: { kind: 'expr', expr: '1 > 2' } } })
  const l = modelLive(r, () => null)
  assert.equal(l.level, 1)
  assert.equal(l.visible, false)
})

test('pipes flow from a fixed flag or a binding, and the fluid colour can follow a phase', () => {
  assert.equal(pipeLive(row('p', 'pipe3d', { flow: true }), () => null).flow, true)
  const b = row('p', 'pipe3d', {
    color: '#4f86c6',
    bindings: {
      flow: { kind: 'expr', expr: '{d/pump} > 0' },
      color: { kind: 'map', expr: '{d/phase}', cases: [{ op: '==', v: 2, out: '#b98fc9' }], else: '#7d9bbf' },
    },
  })
  assert.deepEqual(pipeLive(b, r => (r === 'd/pump' ? 1 : 2)), { flow: true, color: '#b98fc9' })
  assert.deepEqual(pipeLive(b, () => 0), { flow: false, color: '#7d9bbf' })
  assert.equal(pipeLive(b, () => null).flow, false)
})

test('key figures format their value', () => {
  const k = row('k', 'kpi3d', { label: 'Yield', unit: '%', format: '%.1f', bindings: { value: { kind: 'tag', tag: 'd/y' } } })
  assert.deepEqual(kpiLive(k, () => 76.27), { label: 'Yield', value: '76.3', unit: '%' })
  assert.equal(kpiLive(k, () => null).value, '----')
})

test('row checks match the server (src/screen_parts.rs)', () => {
  assert.deepEqual(sceneRowErrors('model3d', { model: 'tank', bottom: 'cone', h: 5 }), [])
  assert.equal(sceneRowErrors('model3d', { model: 'spaceship' }).length, 1)
  assert.equal(sceneRowErrors('model3d', { h: 'tall' }).length, 1)
  assert.deepEqual(sceneRowErrors('pipe3d', { points: [[0, 0, 0], [1, 0, 0]] }), [])
  assert.equal(sceneRowErrors('pipe3d', { points: [[0, 0]] }).length, 1)
  assert.equal(sceneRowErrors('area3d', { camera: { pos: [1, 2] } }).length, 1)
})

test('frameCamera looks at the middle of what it frames from the south', () => {
  const c = frameCamera(10, -4, 20, 10, 6)
  assert.equal(c.target[0], 10)
  assert.equal(c.target[2], -4)
  assert.ok(c.pos[2] > -4 && c.pos[1] > 0)
})

// The industry templates ship a 3D layout (templates/tools/scene3d.py).
const root = fileURLToPath(new URL('../../templates/', import.meta.url))
for (const [dir, scene, areas] of [
  ['dry-fractionation', 'frac_3d', 5], ['physical-refinery', 'refinery_3d', 8], ['liquid-food', 'food_3d', 7],
] as const) {
  test(`the ${dir} template has a 3D screen whose links resolve`, () => {
    const text = readFileSync(`${root}${dir}/project.yaml`, 'utf8')
    // The project file is YAML; the 3D screen rows are found by their ids without a YAML parser.
    assert.ok(text.includes(`id: ${scene}`), 'the 3D screen')
    assert.ok(text.includes("view: 3d"), 'its settings row')
    assert.equal((text.match(/equipment_type: area3d/g) ?? []).length, areas)
    assert.ok((text.match(/equipment_type: model3d/g) ?? []).length >= 15)
    assert.ok((text.match(/equipment_type: pipe3d/g) ?? []).length >= 15)
    for (const m of text.matchAll(/model: ([a-z_]+)/g)) assert.ok((MODEL_KINDS as readonly string[]).includes(m[1]), `model ${m[1]}`)
    for (const m of text.matchAll(/scene3d:\s*\n\s*screen: ([a-z0-9_]+)/g)) assert.equal(m[1], scene, '2D screens link to the 3D screen')
  })
}
