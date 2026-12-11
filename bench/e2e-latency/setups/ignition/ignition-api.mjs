// Signs in to the Ignition gateway web UI in headless Chromium and sends gateway API calls from inside
// the page, with the session's CSRF token (no API key needed).
// Usage: IGNITION_PASSWORD=<admin password> node ignition-api.mjs <calls.json>
//   calls: [{ method, path, body? (JSON, or a base64 zip with contentType "application/zip"), contentType? }]
import { chromium } from "playwright-core";
import fs from "node:fs";
const calls = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const b = await chromium.launch(process.env.CHROMIUM ? { executablePath: process.env.CHROMIUM } : {});
const ctx = await b.newContext();
const p = await ctx.newPage();
const base = process.env.IGNITION_URL ?? "http://127.0.0.1:8088";
await p.goto(base + "/app/home"); await p.waitForTimeout(2500);
await p.getByText("No thanks, I'd like to start from scratch").click({ timeout: 2000 }).catch(() => {});
await p.getByText("Log In").first().click(); await p.waitForTimeout(2000);
await p.locator("input[name=username]").fill("admin"); await p.keyboard.press("Enter"); await p.waitForTimeout(1500);
await p.locator("input[type=password]").first().fill(process.env.IGNITION_PASSWORD); await p.keyboard.press("Enter");
await p.waitForURL(/app\/home/, { timeout: 30000 }); await p.waitForTimeout(1500);
for (const c of calls) {
  const out = await p.evaluate(async (c) => {
    const sess = await (await fetch("/data/app/session")).json();
    const csrf = sess.csrfToken ?? sess.csrf ?? sess["csrf-token"] ?? JSON.stringify(sess).match(/"csrf[^"]*":"([^"]+)"/i)?.[1];
    const init = { method: c.method, headers: { "X-CSRF-Token": csrf } };
    if (c.body !== undefined) {
      if (c.contentType === "application/zip") { init.body = Uint8Array.from(atob(c.body), (ch) => ch.charCodeAt(0)); }
      else init.body = typeof c.body === "string" ? c.body : JSON.stringify(c.body);
      init.headers["Content-Type"] = c.contentType || "application/json";
    }
    const r = await fetch(c.path, init); return { status: r.status, text: (await r.text()).slice(0, 3000) };
  }, c);
  console.log(c.method, c.path, out.status, out.text.slice(0, Number(process.env.MAX || 600)));
}
await b.close();
