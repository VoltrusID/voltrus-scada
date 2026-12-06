import assert from 'node:assert/strict'
import { test } from 'node:test'
import { breaksPlaybook, playbookPattern } from '../src/namingPlaybook.ts'

const rule = { pattern: '[a-z][a-z0-9]*(_[a-z0-9]+)*', description: 'snake case', applies_to: 'key' as const, file: 'playbook/tag-naming.yaml' }

test('a playbook rule checks the key or the name, in full', () => {
  assert.equal(breaksPlaybook(rule, { key: 't101_level', name: 'T-101 level' }), false)
  assert.equal(breaksPlaybook(rule, { key: 'Pump1Run', name: 'Pump' }), true)
  assert.equal(breaksPlaybook(rule, { key: 'level_', name: 'x' }), true, 'anchored at both ends')
  const byName = { ...rule, pattern: '[A-Z]{2,4}-\\d{3}.*', applies_to: 'name' as const }
  assert.equal(breaksPlaybook(byName, { key: 'anything', name: 'TT-101 level' }), false)
  assert.equal(breaksPlaybook(byName, { key: 'anything', name: 'level' }), true)
  // A bad expression selects nothing rather than everything.
  assert.equal(breaksPlaybook({ ...rule, pattern: '(' }, { key: 'x', name: 'x' }), false)
})

test('the wizard gets the description and the exact expression', () => {
  assert.equal(playbookPattern(rule), 'snake case (must match the regular expression [a-z][a-z0-9]*(_[a-z0-9]+)*)')
  assert.equal(playbookPattern({ ...rule, description: null }), 'Must match the regular expression [a-z][a-z0-9]*(_[a-z0-9]+)*')
})
