// Writes parts.json: what the web's drawing parts give (client/src/scada2:
// format.ts, parts.ts, animation.ts) for a list of formats, texts, fills and
// motions, so `mimic::parts` checks the native port against the web code
// itself. CI runs this and fails when the file it writes differs from the one
// committed (native.yml).
//
// From the repository root, with Node 23.6 or later:
//
//   node native/tests/fixtures/designer/parts.mts

import { writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const scada = join(here, '../../../../client/src/scada2')
const F = await import(join(scada, 'format.ts'))
const P = await import(join(scada, 'parts.ts'))
const A = await import(join(scada, 'animation.ts'))

const formats = [
  '%s', '%d', '%i', '%.1f m³/h', '%05.1f', '%f', '%.0f %%', '%+d', '% d', '%-8d|', '%8.2f|', '%05d', '%e', '%.2E', '%g', '%.3g', '%G',
  '%x', '%X', '%#x', '%#X', '%o', '%#o', '%b', '%#010b', '%08x', '%.3s', '%10s|', '%-10s|', '100%%', 'plain', '%', '%q', '%d of %d', '%.2f', '%33d', '%-05d|', '%+.1f',
]
const values: unknown[] = [0, 1, -1, 42, 12.345, -2.5, 2.5, 0.05, -0.04, 99.6, 255, -255, 1234567.891, 1e-7, 1e21, 0.1 + 0.2, '', 'Run', '12.5', ' 7 ', 'höhe', true, false, null]
const format = formats.flatMap(f => values.map(v => [f, v, F.formatValue(f, v)]))

const texts = [
  {}, { text: 'Pump' }, { text: 'Pump', value: '' }, { text: 'Pump', value: null }, { text: 'Pump', value: 3.14159 }, { text: 'Pump', value: 3.14159, format: '%.1f bar' },
  { text: 'Pump', value: 0, format: '%d' }, { text: 'Pump', value: 'ON', format: '' }, { text: 12 }, { text: null }, { text: 'a\nb' }, { text: true },
].map(c => [c, P.displayText(c)])

const fills = [0, 25, 50, 100, 130, -5, 'x'].flatMap(p => ['up', 'down', 'left', 'right', undefined].map(d => { const r = P.fillClip(p, d, 200, 80); return [p, d ?? null, [r.x, r.y, r.width, r.height]] }))

const dashes = ['solid', 'dash', 'dot', 'dash_dot', 'dash_dot_dot', 'other'].flatMap(d => [0.5, 1, 3].map(w => [d, w, P.dashArray(d, w) ?? null]))

const blinks = [
  ['shape', {}], ['shape', { blink: true }], ['shape', { blink: true, blinkFill: '#f00' }], ['shape', { blink: true, blinkStroke: '#f00', blinkSpeed: 'fast' }], ['shape', { blink: false, blinkFill: '#f00' }],
  ['text', { blink: true, blinkColor: '#f00', blinkSpeed: 'slow' }], ['text', { blink: true, blinkFill: '#f00' }], ['gauge', { blink: true, blinkFill: '#f00', blinkSpeed: 'odd' }], ['shape', { blink: 1 }],
].map(([t, c]) => [t, c, A.blinkOf(t, c), A.blinkPeriod(c)])

writeFileSync(join(here, 'parts.json'), JSON.stringify({ format, texts, fills, dashes, blinks }).replace(/\],\[/g, '],\n[') + '\n')
console.log(`parts.json: ${format.length} formats`)
