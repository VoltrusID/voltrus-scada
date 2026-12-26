// Browser smoke run of what a new customer meets first, against a server that
// was just started for the first time in an empty folder. Not part of
// `npm test`: it needs a server and a browser. All in one, as CI runs it:
//   scripts/smoke-first-run.sh target/release/voltrus [screenshot-dir]
//
// The sign-in page says who to sign in as and where the generated password is,
// but only on the server's own computer, and no longer once admin has chosen a
// password. The empty dashboard leads an admin to Quick Start and tells an
// operator whom to ask. A gauge shows a needle and a number only while its
// device answers (this script is the Modbus device).

import assert from 'node:assert/strict'
import { mkdirSync } from 'node:fs'
import { createServer } from 'node:net'
import { join } from 'node:path'

const pw = await import(process.env.PLAYWRIGHT_CORE ?? 'playwright-core')
const { chromium } = pw.chromium ? pw : pw.default
const BASE = process.env.VOLTRUS_URL
const INITIAL = process.env.VOLTRUS_INITIAL_PASSWORD
const shots = process.argv[2]
if (!BASE || !INITIAL) throw new Error('set VOLTRUS_URL and VOLTRUS_INITIAL_PASSWORD')
if (shots) mkdirSync(shots, { recursive: true })
const PASSWORD = 'first-run-smoke-1'
const step = msg => console.log(`· ${msg}`)

/** A Modbus TCP device whose every register reads 42; `stop` makes it disappear. */
async function modbusDevice() {
  const sockets = new Set()
  const server = createServer(socket => {
    sockets.add(socket)
    socket.on('error', () => {})
    socket.on('close', () => sockets.delete(socket))
    let buf = Buffer.alloc(0)
    socket.on('data', chunk => {
      buf = Buffer.concat([buf, chunk])
      while (buf.length >= 12) {
        const count = buf.readUInt16BE(10)
        const reply = Buffer.alloc(9 + 2 * count)
        buf.copy(reply, 0, 0, 4)
        reply.writeUInt16BE(3 + 2 * count, 4)
        reply[6] = buf[6]
        reply[7] = buf[7]
        reply[8] = 2 * count
        for (let i = 0; i < count; i++) reply.writeUInt16BE(42, 9 + 2 * i)
        buf = buf.subarray(12)
        socket.write(reply)
      }
    })
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  return { port: server.address().port, stop: () => { server.close(); for (const s of sockets) s.destroy() } }
}
const plc = await modbusDevice()
// Keeps answering, as on a real site: its polls keep the live feed running.
const meter = await modbusDevice()

const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM || undefined })
const errors = []
async function open(lang = 'en') {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, locale: lang })
  await context.addInitScript(() => localStorage.setItem('voltrus-theme', 'dark'))
  const page = await context.newPage()
  page.on('pageerror', e => errors.push(String(e)))
  // The sign-in page's help depends on this answer: a check that it is absent must come after it.
  await Promise.all([page.waitForResponse(r => r.url().endsWith('/api/v1/auth/providers')), page.goto(BASE)])
  return page
}
const shot = async (page, name) => { if (shots) await page.screenshot({ path: join(shots, `${name}.png`) }) }
const signIn = async (page, user, password) => {
  await page.locator('#login-username').fill(user)
  await page.locator('#login-password').fill(password)
  await page.locator('button[type=submit]').click()
}
/** Signs in with a password someone else chose and picks `password`. */
const firstSignIn = async (page, user, given, password) => {
  await signIn(page, user, given)
  await page.locator('input[type=password]').nth(2).waitFor()
  for (const [i, value] of [given, password, password].entries()) await page.locator('input[type=password]').nth(i).fill(value)
  await page.locator('button[type=submit]').click()
}
/** The pixels of the gauge's canvas that have the tag's blue: its needle and figure. */
const bluePixels = page => page.locator('canvas').first().evaluate(cv => {
  const { data } = cv.getContext('2d').getImageData(0, 0, cv.width, cv.height)
  let n = 0
  for (let i = 0; i < data.length; i += 4) if (data[i + 2] > 180 && data[i] < 110 && data[i + 3] > 200) n++
  return n
})

let page
try {
  step('the sign-in page helps on this computer, without the password')
  page = await open()
  const help = page.getByRole('region', { name: 'First time here?' })
  await help.waitFor()
  assert.match(await help.textContent(), /Sign in as admin.*initial-admin-password/)
  const body = await (await page.request.get(`${BASE}/api/v1/auth/providers`)).text()
  assert.ok(!body.includes(INITIAL), 'the password is not served')
  const proxied = await (await page.request.get(`${BASE}/api/v1/auth/providers`, { headers: { 'X-Forwarded-For': '203.0.113.9' } })).json()
  assert.equal(proxied.first_sign_in, null, 'a proxied visitor is told nothing')
  await shot(page, '1-sign-in-help')

  step('a new admin lands on an empty dashboard that says what to do')
  await firstSignIn(page, 'admin', INITIAL, PASSWORD)
  await page.getByRole('heading', { name: 'No devices yet' }).waitFor()
  await shot(page, '2-empty-dashboard-admin')

  step('once the password is chosen, the sign-in help is gone')
  const visitor = await open()
  await visitor.locator('#login-username').waitFor()
  await visitor.waitForTimeout(500)
  assert.equal(await visitor.getByText('First time here?').count(), 0)

  step('an operator is told whom to ask')
  const made = await page.request.post(`${BASE}/api/v1/users`, { data: { username: 'op', password: 'given-by-admin-1', role: 'operator' } })
  assert.ok(made.ok(), `create operator (${made.status()})`)
  await firstSignIn(visitor, 'op', 'given-by-admin-1', PASSWORD)
  await visitor.getByText(/ask an administrator/).waitFor()
  assert.equal(await visitor.getByRole('button', { name: 'Add a device' }).count(), 0)
  await shot(visitor, '3-empty-dashboard-operator')

  step('Quick Start and Add a device open the right page')
  await page.getByRole('button', { name: 'Quick Start' }).click()
  await page.getByRole('heading', { name: 'Quick Start' }).waitFor()
  await page.goto(BASE)
  await page.getByRole('button', { name: 'Add a device' }).click()
  await page.waitForURL(/\/data\?.*tab=modbus/)

  step('a gauge shows the reading of its device')
  for (const [id, port, register] of [['plc', plc.port, 'level'], ['meter', meter.port, 'power']]) {
    const device = await page.request.post(`${BASE}/api/v1/modbus-devices`, { data: {
      id, name: id, ip: '127.0.0.1', port, unit_id: 1, interval_ms: 1000, endianness: 'big',
      registers: [{ name: register, offset: 0, register_type: 'uint16', scale: 1 }],
    } })
    assert.ok(device.ok(), `create device ${id} (${device.status()} ${await device.text()})`)
  }
  const tags = await (await page.request.get(`${BASE}/api/v1/data-sources`)).json()
  const tag = { key: 'level', name: 'Level', device_id: 'plc', source_type: 'modbus', chart_type: 'gauge', color: '#3b82f6', min_val: 0, max_val: 100, decimals: 2 }
  const known = tags.find(t => t.key === 'level')
  const saved = known
    ? await page.request.put(`${BASE}/api/v1/data-sources/${known.id}`, { data: { ...known, ...tag } })
    : await page.request.post(`${BASE}/api/v1/data-sources`, { data: tag })
  assert.ok(saved.ok(), `create tag (${saved.status()} ${await saved.text()})`)
  await page.goto(BASE)
  await page.getByText('42.00').first().waitFor({ timeout: 30_000 })
  await page.waitForTimeout(500)
  assert.ok(await bluePixels(page) > 50, 'needle and figure drawn')
  await shot(page, '4-gauge-live')

  step('the device stops answering: OFFLINE, no needle and no number')
  plc.stop()
  await page.getByText('OFFLINE').first().waitFor({ timeout: 60_000 })
  await page.waitForTimeout(500)
  assert.equal(await bluePixels(page), 0, 'no needle or figure')
  await shot(page, '5-gauge-offline')
} catch (e) {
  if (page) await shot(page, 'failure')
  console.error('page errors:', errors)
  throw e
}
assert.deepEqual(errors, [], 'no page errors')
await browser.close()
meter.stop()
console.log('first-run smoke: ok')
