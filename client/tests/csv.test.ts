// The analytics export wrote the metric's name as it is, so a comma in it added a column.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { csvField } from '../src/csv.ts'

test('a text stays one CSV column and is never a formula', () => {
  assert.equal(csvField('ac_power'), 'ac_power')
  assert.equal(csvField('Tank 1, "A"'), '"Tank 1, ""A"""')
  assert.equal(csvField('=1+1'), "'=1+1")
  assert.equal(csvField('@x,y'), "\"'@x,y\"")
  assert.equal(csvField('-5'), '-5')
})
