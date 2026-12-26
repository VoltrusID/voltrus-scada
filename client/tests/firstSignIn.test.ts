import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { firstSignInFrom, PASSWORD_PATHS } from '../src/firstSignIn.ts'

test('help only for a place the client knows, on a page opened by a loopback address', () => {
  for (const host of ['localhost', '127.0.0.1', '[::1]']) {
    assert.equal(firstSignInFrom({ first_sign_in: 'windows_station' }, host), 'windows_station')
  }
  // A proxy that hides itself can make the server take a visitor for a local one.
  for (const host of ['scada.example.com', '192.168.1.20', '127.0.0.1.example.com', '']) {
    assert.equal(firstSignInFrom({ first_sign_in: 'windows_station' }, host), null, host)
  }
  for (const body of [null, undefined, 'x', {}, { first_sign_in: null }, { first_sign_in: true }, { first_sign_in: 'C:\\x' }]) {
    assert.equal(firstSignInFrom(body, 'localhost'), null, JSON.stringify(body))
  }
})

test('the places and the file name are the ones the server uses', () => {
  const rust = (p: string) => readFileSync(new URL(`../../src/${p}`, import.meta.url), 'utf8')
  const providers = rust('api/auth/providers.rs')
  const file = rust('storage/settings_seed.rs').match(/INITIAL_ADMIN_PASSWORD_FILE: &str = "([^"]+)"/)?.[1]
  assert.ok(file)
  for (const [place, path] of Object.entries(PASSWORD_PATHS)) {
    assert.ok(providers.includes(`"${place}"`), place)
    if (path) assert.ok(path.endsWith(file), path)
  }
})
