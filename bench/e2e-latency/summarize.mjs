// Prints a Markdown table from result files: node summarize.mjs results/2026-12-11/*.json
import fs from "node:fs";
const rows = process.argv.slice(2).map((f) => ({ f, ...JSON.parse(fs.readFileSync(f, "utf8")) }));
const ms = (s) => `${s.p50} / ${s.p95} / ${s.p99}`;
console.log("| Run | Changes (missed) | Machine → painted p50 / p95 / p99 ms | → received p50 | → first read p50 | First read → painted p50 / p95 / p99 | Read interval ms | CPU % of one core | Memory MiB | Load avg |");
console.log("|---|---|---|---|---|---|---|---|---|---|");
for (const r of rows) {
  const load = r.host.loadavg1;
  console.log(`| ${r.f.split("/").pop().replace(".json", "")} | ${r.config.changes} (${r.misses}) | ${ms(r.machineToPaintMs)} | ${r.machineToReceivedMs?.p50 ?? "–"} | ${r.machineToFirstReadMs.p50} | ${ms(r.firstReadToPaintMs)} | ${r.observedReadIntervalMs ?? "–"} | ${r.productCgroup?.cpuPctOfOneCore ?? "–"} | ${r.productCgroup?.memMiBEnd ?? "–"} | ${Math.min(...load).toFixed(1)}–${Math.max(...load).toFixed(1)} |`);
}

// Pooled over every run of a product (file names <product>-r<N>.json): one percentile set from all samples.
const byProduct = {};
for (const r of rows) if (r.samples) (byProduct[r.product] ??= []).push(r);
const pct = (a) => {
  const s = a.filter((x) => x != null).sort((x, y) => x - y);
  const q = (p) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
  return { n: s.length, p50: q(0.5), p95: q(0.95), p99: q(0.99) };
};
console.log("\n| Product (pooled) | Samples (missed) | Machine → painted p50 / p95 / p99 ms | Machine → first read p50 | First read → painted p50 / p95 / p99 | CPU % (runs) | Memory MiB (runs) |");
console.log("|---|---|---|---|---|---|---|");
for (const [p, rs] of Object.entries(byProduct)) {
  const all = rs.flatMap((r) => r.samples);
  const a = pct(all.map((s) => s.toPaint)), b = pct(all.map((s) => s.toRead)), c = pct(all.map((s) => s.readToPaint));
  const range = (f) => { const v = rs.map(f).filter((x) => x != null); return v.length ? `${Math.min(...v)}–${Math.max(...v)}` : "–"; };
  console.log(`| ${p} | ${a.n} (${rs.reduce((n, r) => n + r.misses, 0)}) | ${a.p50} / ${a.p95} / ${a.p99} | ${b.p50} | ${c.p50} / ${c.p95} / ${c.p99} | ${range((r) => r.productCgroup?.cpuPctOfOneCore)} | ${range((r) => r.productCgroup?.memMiBEnd)} |`);
}
