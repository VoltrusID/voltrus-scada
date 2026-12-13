// Value labels of 3D screens (scada2/labelLayout.ts): no two shown labels
// overlap, nearby labels move off their anchor instead, and labels with no
// free spot hide unless pinned.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { candidates, leaderEnd, placeLabels, type LabelIn, type Rect } from '../src/scada2/labelLayout.ts'

const view = { width: 1600, height: 900 }
const label = (id: string, x: number, y: number, extra: Partial<LabelIn> = {}): LabelIn => ({ id, x, y, w: 90, h: 40, priority: 0, ...extra })
const box = (l: LabelIn, p: { dx: number; dy: number }): Rect => ({
  x0: l.x + p.dx - l.w / 2, y0: l.y + p.dy - l.h / 2, x1: l.x + p.dx + l.w / 2, y1: l.y + p.dy + l.h / 2,
})
const overlap = (a: Rect, b: Rect) => a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1

function assertNoOverlap(labels: LabelIn[], placed: ReturnType<typeof placeLabels>) {
  const shown = labels.filter(l => placed.get(l.id)!.shown).map(l => box(l, placed.get(l.id)!))
  for (let i = 0; i < shown.length; i++) for (let j = i + 1; j < shown.length; j++) {
    assert.equal(overlap(shown[i], shown[j]), false, `labels ${i} and ${j} overlap`)
  }
}

test('a label with room stays on its anchor', () => {
  const p = placeLabels([label('a', 400, 400), label('b', 800, 400)], view)
  assert.deepEqual(p.get('a'), { dx: 0, dy: 0, shown: true })
  assert.deepEqual(p.get('b'), { dx: 0, dy: 0, shown: true })
})

test('two labels on nearly the same spot: the higher priority one keeps it, the other moves', () => {
  const ls = [label('tk101', 300, 300), label('tk102', 330, 302, { priority: 5 })]
  const p = placeLabels(ls, view)
  assert.deepEqual(p.get('tk102'), { dx: 0, dy: 0, shown: true })
  const a = p.get('tk101')!
  assert.equal(a.shown, true)
  assert.notDeepEqual([a.dx, a.dy], [0, 0])
  assertNoOverlap(ls, p)
})

test('a crowd of labels never overlaps; those with no spot hide', () => {
  const ls = Array.from({ length: 40 }, (_, i) => label(`m${i}`, 500 + (i % 5) * 12, 400 + Math.floor(i / 5) * 6))
  const p = placeLabels(ls, view)
  assertNoOverlap(ls, p)
  const shown = ls.filter(l => p.get(l.id)!.shown).length
  assert.ok(shown >= 8 && shown < 40, `shown ${shown}`)
})

test('a pinned label (hovered or selected) is always shown, first', () => {
  const ls = Array.from({ length: 30 }, (_, i) => label(`m${i}`, 500, 400, { priority: 10 }))
  ls.push(label('hover', 500, 400, { pinned: true }))
  const p = placeLabels(ls, view)
  assert.deepEqual(p.get('hover'), { dx: 0, dy: 0, shown: true })
  assertNoOverlap(ls, p)
})

test('labels keep last frame\'s spot while it is free (no hopping)', () => {
  const a = label('a', 300, 300, { priority: 1 })
  const b = label('b', 310, 300, { prev: { dx: 94, dy: 0 } })
  const p = placeLabels([a, b], view)
  assert.deepEqual(p.get('b'), { dx: 94, dy: 0, shown: true })
})

test('labels avoid panels over the canvas and stay inside it', () => {
  const panel: Rect = { x0: 0, y0: 0, x1: 240, y1: 500 }
  const ls = [label('a', 250, 300), label('b', 1590, 450)]
  const p = placeLabels(ls, { ...view, reserved: [panel] })
  for (const l of ls) {
    const r = box(l, p.get(l.id)!)
    assert.equal(overlap(r, panel), false)
    assert.ok(r.x0 >= -2 && r.x1 <= view.width + 2, `${l.id} inside`)
  }
})

test('candidates start at the anchor and climb before going below', () => {
  const c = candidates(90, 40)
  assert.deepEqual(c[0], { dx: 0, dy: 0 })
  assert.ok(c[1].dy < 0)
  const firstBelow = c.findIndex(o => o.dy > 0)
  assert.ok(firstBelow > c.findIndex(o => o.dy < 0))
})

test('leader lines run from the anchor to the nearest edge of a moved label', () => {
  assert.equal(leaderEnd({ dx: 0, dy: 0 }, 90, 40), null)
  assert.deepEqual(leaderEnd({ dx: 0, dy: -44 }, 90, 40), { dx: 0, dy: -24 })
  assert.deepEqual(leaderEnd({ dx: 94, dy: 0 }, 90, 40), { dx: 49, dy: 0 })
})
