// Idle footprint: the product polls the harness's Modbus server (100 registers, background tags
// changing once a second), no browser is open. Reads the product's cgroup over a window:
// CPU as % of one core, memory as memory.current minus inactive_file (what docker stats shows).
//
// Usage: node idle.mjs --cgroup <dir> [--warmup-s 120] [--window-s 60] [--port 5502] [--out file.json] [--label text]
import fs from "node:fs";
import os from "node:os";
import { startModbusServer } from "./modbus-server.mjs";

const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => {
    if (a.startsWith("--")) acc.push([a.slice(2), all[i + 1] && !all[i + 1].startsWith("--") ? all[i + 1] : "true"]);
    return acc;
  }, []),
);
const cg = args.cgroup;
const WARMUP = Number(args["warmup-s"] ?? 120);
const WINDOW = Number(args["window-s"] ?? 60);
const modbus = await startModbusServer({ port: Number(args.port ?? 5502), count: 125 });
const bg = setInterval(() => {
  for (let i = 1; i < 100; i++) modbus.regs[i] = (Math.random() * 1000) | 0;
}, 1000);

const kv = (f) => Object.fromEntries(fs.readFileSync(`${cg}/${f}`, "utf8").trim().split("\n").map((l) => l.split(" ")).map(([k, v]) => [k, Number(v)]));
const read = () => ({
  t: Date.now(),
  cpu: kv("cpu.stat").usage_usec,
  mem: Number(fs.readFileSync(`${cg}/memory.current`, "utf8")) - kv("memory.stat").inactive_file,
  reads: modbus.reads,
});
await new Promise((r) => setTimeout(r, WARMUP * 1000));
const a = read();
const mem = [];
for (let s = 0; s < WINDOW; s++) {
  await new Promise((r) => setTimeout(r, 1000));
  mem.push(read().mem);
}
const b = read();
clearInterval(bg);
await modbus.close();
const result = {
  label: args.label ?? null,
  date: new Date().toISOString(),
  cgroup: cg,
  windowS: (b.t - a.t) / 1000,
  cpuPctOfOneCore: +((100 * (b.cpu - a.cpu)) / ((b.t - a.t) * 1000)).toFixed(2),
  memMiB: { min: +(Math.min(...mem) / 2 ** 20).toFixed(1), max: +(Math.max(...mem) / 2 ** 20).toFixed(1) },
  readsPerS: +((b.reads - a.reads) / ((b.t - a.t) / 1000)).toFixed(1),
  loadavg1: os.loadavg()[0],
};
console.log(JSON.stringify(result));
if (args.out) fs.writeFileSync(args.out, JSON.stringify(result, null, 2) + "\n");
