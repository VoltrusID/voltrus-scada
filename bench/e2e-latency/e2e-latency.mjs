// Machine change -> painted browser frame, for any web HMI that polls a Modbus TCP device.
//
//   start: the harness changes holding register 0 of its own Modbus server (modbus-server.mjs),
//          at a random moment, and takes t0 just before the change;
//   then:  the product polls the register, processes it and pushes it to its web client;
//   end:   the probe element in a headless Chromium shows the new value (MutationObserver),
//          timed at the next requestAnimationFrame callback.
// The Modbus server, the browser and the product run on one host, so all times share one clock.
// The server also records when the product first read the register after the change, which
// splits each sample into "waiting for the poll" and "the product's own path".
//
// Usage: node e2e-latency.mjs --product <name> [--changes 100] [--tags 100] [--port 5502]
//          [--background-ms 1000] [--out result.json] [product options, see adapters.mjs]
import { chromium } from "playwright-core";
import os from "node:os";
import fs from "node:fs";
import { startModbusServer } from "./modbus-server.mjs";
import { adapters } from "./adapters.mjs";

const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => {
    if (a.startsWith("--")) acc.push([a.slice(2), all[i + 1] && !all[i + 1].startsWith("--") ? all[i + 1] : "true"]);
    return acc;
  }, []),
);
const product = adapters[args.product];
if (!product) {
  console.error(`--product must be one of: ${Object.keys(adapters).join(", ")}`);
  process.exit(2);
}
const N = Number(args.changes ?? 100);
const TAGS = Number(args.tags ?? 100);
const PORT = Number(args.port ?? product.port ?? 5502);
const BACKGROUND_MS = Number(args["background-ms"] ?? 1000);
const PROBE = 0; // register 0 is the probe tag; registers 1..TAGS-1 are background tags

const modbus = await startModbusServer({ port: PORT, count: Math.max(TAGS, 125) });
// Background tags change once per BACKGROUND_MS, so the product has real traffic besides the probe.
const bg = setInterval(() => {
  for (let i = 1; i < TAGS; i++) modbus.regs[i] = (Math.random() * 1000) | 0;
}, BACKGROUND_MS);

const executablePath = args.chromium ?? process.env.CHROMIUM;
const browser = await chromium.launch({ headless: true, ...(executablePath ? { executablePath } : {}) });
const browserVersion = browser.version();
const page = await browser.newPage({ viewport: { width: 1920, height: 1080 } });
// Arrival time of every WebSocket message the page receives, to split "received" from "painted":
// for each change, the first message after the product read the register (an approximation:
// a background tag's message can arrive first, about 1 % of the time at 1 s background changes).
await page.addInitScript(() => {
  window.__wsIn = [];
  const Native = window.WebSocket;
  window.WebSocket = class extends Native {
    constructor(...a) {
      super(...a);
      this.addEventListener("message", () => window.__wsIn.push(Date.now()));
    }
  };
});
const ctx = { args, modbus, page, probe: PROBE, tags: TAGS };
await product.prepare?.(ctx);
const log = (...a) => args.verbose && console.error(new Date().toISOString(), ...a);
log("opening");
await product.open(ctx);
log("opened, waiting for the initial value");
const selector = product.probeSelector ?? "body";

// A value is shown when the probe element's text holds it as a whole number (optionally with
// zero decimals, "537" or "537.0"), so thousands separators and units do not matter.
await page.evaluate(() => {
  window.__probeShown = (el, v) => new RegExp(`(^|[^\\d.])${v}(\\.0+)?($|[^\\d])`).test(el?.textContent ?? "");
});
// Before measuring, the product must be connected and showing the probe's current value
// (products back off between reconnects, so this can take a while after start).
const INITIAL = 99;
modbus.set(PROBE, INITIAL);
await page.waitForFunction(({ sel, v }) => window.__probeShown(document.querySelector(sel), v), { sel: selector, v: INITIAL }, { timeout: 120_000, polling: 100 });
await page.waitForTimeout(3000);

// Optional: CPU and memory of the product's cgroup over the measuring window (--cgroup <dir>),
// read like docker stats: memory.current minus inactive_file.
const cg = args.cgroup;
const cgRead = () => {
  if (!cg) return null;
  const kv = (f) => Object.fromEntries(fs.readFileSync(`${cg}/${f}`, "utf8").trim().split("\n").map((l) => l.split(" ")).map(([k, v]) => [k, Number(v)]));
  const cpu = kv("cpu.stat").usage_usec;
  const mem = Number(fs.readFileSync(`${cg}/memory.current`, "utf8")) - kv("memory.stat").inactive_file;
  return { t: Date.now(), cpu, mem };
};
const cg0 = cgRead();
const reads0 = { n: modbus.reads, t: Date.now() };
log("measuring");
const samples = [];
const load = [os.loadavg()[0]];
let prev = INITIAL;
for (let i = 0; i < N; i++) {
  let v;
  do v = 100 + ((Math.random() * 800) | 0);
  while (v === prev);
  prev = v;
  const seen = page.evaluate(
    ({ sel, v }) =>
      new Promise((resolve) => {
        const el = document.querySelector(sel);
        const done = () => {
          obs.disconnect();
          clearTimeout(timer);
          // Wait for the next frame so the change is painted, then report the wall-clock time.
          requestAnimationFrame(() => resolve(Date.now()));
        };
        const obs = new MutationObserver(() => {
          if (window.__probeShown(el, v)) done();
        });
        obs.observe(el, { subtree: true, childList: true, characterData: true, attributes: true });
        const timer = setTimeout(() => {
          obs.disconnect();
          resolve(null);
        }, 5000);
      }),
    { sel: selector, v },
  );
  await page.waitForTimeout(20); // the observer is in place
  // Change at a random moment inside a second, so the change has no fixed phase to the poll.
  await new Promise((r) => setTimeout(r, Math.random() * 1000));
  const t0 = Date.now();
  modbus.set(PROBE, v);
  const shown = await seen;
  const read = modbus.firstReadAfterSet(PROBE);
  samples.push({ i, v, t0, read, shown, toPaint: shown && shown - t0, toRead: read && read - t0, readToPaint: shown && read && shown - read });
  log(i, samples.at(-1).toPaint, samples.at(-1).toRead);
  await page.waitForTimeout(150);
  if (i % 10 === 0) load.push(os.loadavg()[0]);
}
const cg1 = cgRead();
const reads1 = { n: modbus.reads, t: Date.now() };
const wsIn = await page.evaluate(() => window.__wsIn);
for (const s of samples) {
  const at = s.read != null ? wsIn.find((t) => t >= s.read) : undefined;
  s.received = at ?? null;
  s.toReceived = at != null ? at - s.t0 : null;
}
clearInterval(bg);
await product.finish?.(ctx);
await browser.close();
await modbus.close();

const stats = (a) => {
  const s = a.filter((x) => x != null).sort((x, y) => x - y);
  const q = (p) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
  return { n: s.length, p50: q(0.5), p95: q(0.95), p99: q(0.99), max: s[s.length - 1] };
};
const result = {
  product: args.product,
  productVersion: (await product.version?.(ctx)) ?? args.version ?? null,
  date: new Date().toISOString(),
  host: { cpu: os.cpus()[0].model, threads: os.cpus().length, memGiB: Math.round(os.totalmem() / 2 ** 30), kernel: os.release(), loadavg1: load },
  browser: `chromium ${browserVersion} headless`,
  config: { changes: N, tags: TAGS, pollMs: Number(args["poll-ms"] ?? 50), backgroundMs: BACKGROUND_MS, probeSelector: selector },
  productCgroup: cg0 && { path: cg, cpuPctOfOneCore: +((100 * (cg1.cpu - cg0.cpu)) / ((cg1.t - cg0.t) * 1000)).toFixed(2), memMiBEnd: +(cg1.mem / 2 ** 20).toFixed(1), windowS: (cg1.t - cg0.t) / 1000 },
  // Mean time between the product's Modbus reads over the window (several reads per poll if it splits the block).
  observedReadIntervalMs: +((reads1.t - reads0.t) / Math.max(1, reads1.n - reads0.n)).toFixed(1),
  misses: samples.filter((s) => s.shown == null).length,
  machineToPaintMs: stats(samples.map((s) => s.toPaint)),
  machineToReceivedMs: stats(samples.map((s) => s.toReceived)),
  machineToFirstReadMs: stats(samples.map((s) => s.toRead)),
  firstReadToPaintMs: stats(samples.map((s) => s.readToPaint)),
  samples,
};
const { samples: _, ...summary } = result;
console.log(JSON.stringify(summary, null, 2));
if (args.out) fs.writeFileSync(args.out, JSON.stringify(result, null, 2) + "\n");
