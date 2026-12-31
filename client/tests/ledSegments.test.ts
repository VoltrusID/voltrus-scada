// SCADA-17 W12: the LED display drew segment "a" three times (two extra conditional lines on
// top of the normal one), stacking its opacity. Each of the seven segments is drawn once.
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { test } from 'node:test'
import { LED_DIGIT_H, LED_DIGIT_W, LED_SEGMENTS, ledLayout, ledSegmentLines } from '../src/scada2/widgets/ledSegments.ts'

test('a digit has seven distinct segment lines', () => {
  const lines = ledSegmentLines(28)
  assert.equal(lines.length, 7)
  const keys = new Set(lines.map((l) => `${l.x1},${l.y1},${l.x2},${l.y2}`))
  assert.equal(keys.size, 7)
})

test('segment a is the top bar and moves with the digit offset', () => {
  const [a] = ledSegmentLines(0)
  assert.deepEqual(a, { x1: 3, y1: 1, x2: 19, y2: 1 })
  const [shifted] = ledSegmentLines(56)
  assert.deepEqual(shifted, { x1: 59, y1: 1, x2: 75, y2: 1 })
})

test('the widget draws the segment lines once, with no extra conditional copy', async () => {
  const src = await readFile(new URL('../src/scada2/widgets/LEDDisplayWidget.tsx', import.meta.url), 'utf8')
  assert.equal((src.match(/<line\b/g) ?? []).length, 1, 'one <line> element, mapped over ledSegmentLines')
})

test('digits light the segments people read as that digit', () => {
  const lines = ledSegmentLines(0)
  /** Where a segment is, from its drawn position. */
  const place = (l: (typeof lines)[number]) => (l.y1 === l.y2
    ? l.y1 < 5 ? 'top' : l.y1 > LED_DIGIT_H - 5 ? 'bottom' : 'middle'
    : `${l.y1 < LED_DIGIT_H / 2 ? 'upper' : 'lower'} ${l.x1 < LED_DIGIT_W / 2 ? 'left' : 'right'}`)
  const lit = (c: string) => lines.filter((_, i) => LED_SEGMENTS[c][i] === '1').map(place).sort()
  assert.deepEqual(lit('1'), ['lower right', 'upper right'])
  assert.deepEqual(lit('7'), ['lower right', 'top', 'upper right'])
  assert.deepEqual(lit('2'), ['bottom', 'lower left', 'middle', 'top', 'upper right'])
  assert.deepEqual(lit('5'), ['bottom', 'lower right', 'middle', 'top', 'upper left'])
  assert.deepEqual(lit('4'), ['lower right', 'middle', 'upper left', 'upper right'])
  assert.deepEqual(lit('6'), ['bottom', 'lower left', 'lower right', 'middle', 'top', 'upper left'])
  assert.deepEqual(lit('9'), ['bottom', 'lower right', 'middle', 'top', 'upper left', 'upper right'])
  assert.equal(lit('0').includes('middle'), false)
  assert.equal(lit('8').length, 7)
  assert.equal(new Set(Object.values(LED_SEGMENTS)).size, 11, 'every character looks different')
})

test('a decimal point takes less room than a digit', () => {
  assert.deepEqual(ledLayout('7.3').at, [0, 31, 40])
})
