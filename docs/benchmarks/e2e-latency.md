# Machine change to painted frame: Voltrus SCADA, Node-RED + Dashboard 2.0, FUXA and Ignition

Latest session: 2026-12-31, the released Voltrus SCADA 0.84.0, Node-RED, FUXA and Ignition, on
GitHub-hosted machines. The sessions of 2026-12-11 on a laptop (Voltrus 0.56.2 and 0.57.1) follow
below it. The harness, the product setups and every raw result are in this repository:
[`bench/e2e-latency/`](../../bench/e2e-latency/README.md) and
[`e2e-latency/2026-12-31-v0.84.0/`](e2e-latency/2026-12-31-v0.84.0/).

## What is measured

- **Start:** a Modbus holding register changes on the device. The device is the harness's own Modbus
  TCP server; the harness changes the register at a random moment inside a second and takes t0 just
  before the change.
- **End:** the new value is painted in the product's own web page, in headless Chromium. A
  `MutationObserver` on the probe tag's tile sees the new text, and the time is taken in the next
  `requestAnimationFrame` callback.

Everything runs on one host, so both times come from one clock. Each sample is also split at two
points:

- **first read:** when the product first read the register after the change (the Modbus server logs
  every read). Machine → first read is the wait for the next poll; it depends on the poll interval,
  not on the product.
- **received:** the first WebSocket message the page received after that read. This is an
  approximation (a message for a background tag can come first) and is shown for orientation only.

Every product is measured with the same harness, the same Modbus server, the same browser and the
same page size (100 tags), on the same machine in the same session.

## Session of 2026-12-31: Voltrus SCADA 0.84.0

Two GitHub-hosted machines (4 threads, ubuntu-26.04), one for the latency and one for the footprint.
All four products ran on the same machine in each. Compare products within a table, not numbers
across the two tables or with the laptop sessions below.

| | |
|---|---|
| Latency machine | Intel Xeon 6975P-C, 4 threads, 15 GiB, kernel 7.0.0-1021-aws, load average 0.1–1.3 |
| Footprint machine | AMD EPYC 7763, load average 0.2–0.3 |
| Browser | Chrome Headless Shell 160.0.8195.19 |
| Voltrus SCADA | Core v0.84.0, the Linux x86_64 release file, SHA-256 checked |
| Node-RED | 4.1.18, Dashboard 2.0 1.39.0, node-red-contrib-modbus 5.26.0, Node.js 24 |
| FUXA | 1.3.7-3157, image digest `sha256:a8f41707…` |
| Ignition | 8.3.11, Standard edition in trial mode, image digest `sha256:f781028d…` |

The method, the pages and the 100 tags are those described under [Setup](#setup); Voltrus and
Node-RED ran as systemd services, FUXA and Ignition in containers. The whole session is one workflow
file: [`github-runner.yml`](../../bench/e2e-latency/github-runner.yml).

### Machine change to painted frame (3 runs × 100 changes per product, interleaved)

| Product | Samples (missed) | Machine → painted p50 / p95 / p99 | Machine → first read p50 | First read → painted p50 / p95 / p99 | CPU, % of one core | Memory MiB |
|---|---|---|---|---|---|---|
| Voltrus SCADA 0.84.0 | 300 (0) | **28 / 51 / 57 ms** | 24 ms | 2 / 15 / 17 ms | 1.5–1.6 | 20 |
| Node-RED 4.1.18 + Dashboard 2.0 | 300 (0) | **28 / 50 / 54 ms** | 26 ms | 2 / 6 / 16 ms | 4.7–5.2 | 100–114 |
| FUXA 1.3.7 | 300 (0) | **37 / 61 / 62 ms** | 25 ms | 12 / 13 / 13 ms | 1.5–2.0 | 61–74 |
| Ignition 8.3.11 (trial mode), Perspective | 300 (0) | **53 / 91 / 119 ms** | 23 ms | 27 / 68 / 90 ms | 3.1–5.8 | 1173–1252 |

- **Voltrus and Node-RED are level** in the median, on about a third of Node-RED's CPU. Node-RED's
  tail is slightly shorter: 1 ms at p95, 3 ms at p99.
- About 25 ms of every median is the wait for the next 50 ms poll.
- FUXA has the steadiest path from read to screen, and uses about as much CPU as Voltrus.

### Footprint, session of 2026-12-31

| | Voltrus SCADA 0.84.0 | Node-RED 4.1.18 + Dashboard 2.0 | FUXA 1.3.7 | Ignition 8.3.11 (trial mode) |
|---|---|---|---|---|
| Idle: 100 tags polled every 1 s, no browser, 60 s window after 120 s | 0.23 % of one core, 17–18 MiB | 0.19 %, 70–71 MiB | 0.09 %, 57–58 MiB | 2.2 %, 984–988 MiB |
| Download | 31.4 MB release tarball | npm packages (no single download) | 222 MB compressed image | 2.1 GB compressed image |
| On disk | 87 MB (one binary with the web UI inside) | 276 MB `node_modules` plus the Node.js runtime | 952 MB image | 4.44 GB image |
| Start to the operator page answering | 0.14 s first start (new database); restarts 0.03 s, one of five 0.23 s | 0.82–0.90 s | 0.72–0.74 s (`docker start`) | 20–21 s (`docker start`) |

FUXA and Node-RED use less CPU than Voltrus when idle. Voltrus uses the least memory and starts
fastest of the four.

### What changed in Voltrus since 0.57.1

Live values are painted before the trends beside them, and a device is read every `interval_ms`
counted from the start of one read to the start of the next (v0.84.0, VoltrusID/voltrus-scada#152).

# Sessions of 2026-12-11

Measured on 2026-12-11 on one laptop, in two sessions: a first one with Voltrus SCADA 0.56.2,
Node-RED and FUXA, and, after a fix to Voltrus' web client, a second one with Voltrus SCADA 0.57.1,
Node-RED, FUXA and Ignition. The harness, the product setups and every raw result are in this
repository: [`bench/e2e-latency/`](../../bench/e2e-latency/README.md),
[`e2e-latency/2026-12-11-v0.57.1/`](e2e-latency/2026-12-11-v0.57.1/) (second session) and
[`e2e-latency/2026-12-11/`](e2e-latency/2026-12-11/) (first session).

## Setup

```
date:      2026-12-11; second session 22:55–23:45 WIB (UTC+7), first session 19:55–20:45 WIB
host:      AMD Ryzen 5 PRO 4650U (6 cores, 12 threads), 31 GiB RAM, Arch Linux, kernel 7.2.11, governor schedutil
browser:   chrome-headless-shell 159.0.8154.6 (Playwright build 1255), viewport 1920 × 1080, driven by playwright-core 1.66.0
harness:   bench/e2e-latency at the commit of this report, Node.js 26.12.0
```

| | Voltrus SCADA | Node-RED + Dashboard 2.0 | FUXA | Ignition |
|---|---|---|---|---|
| Version | Core v0.57.1 (second session) and v0.56.2 (first session), the Linux x86_64 release builds, SHA-256 checked | node-red 4.1.18, @flowfuse/node-red-dashboard 1.39.0, node-red-contrib-modbus 5.26.0, on Node.js 26.12.0 | 1.3.6-3120, `frangoteam/fuxa` image digest `sha256:5c6e8d28…` (created 2026-12-09), its `modbus-serial` plugin installed through the plugin API (the Settings › Plugins action) | 8.3.11 (b2026113016), Standard edition in **trial mode** (no licence; the trial runs 2 hours and was restarted before the session), official image `inductiveautomation/ignition:8.3` digest `sha256:f781028d…` |
| Runs as | one process, `systemd-run --user --scope` | one Node.js process, `systemd-run --user --scope` | one Docker container, host network | one Docker container (one JVM), host network |
| Device | one Modbus TCP device, unit 1, holding registers 0–99 as 100 uint16 tags, polled every 50 ms | `modbus-read` node: 100 holding registers in one read every 50 ms, a function node splits them | one Modbus TCP device, 100 UInt16 tags, polling 50 ms (a choice in its device dialog) | one Modbus TCP device (Modbus Driver v2), 100 OPC tags `HRUS1`–`HRUS100` in a tag group of 50 ms (Direct, subscribed) |
| Page measured | Overview, Grid view: the dashboard an operator sees after sign-in, one tile per tag | `/dashboard/page1`, one `ui-text` widget per tag | the start view, one value widget per tag | a Perspective session of a view with one flex tile per tag: a name label and a value label bound to the tag |
| Config | [`setups/voltrus-config.py`](../../bench/e2e-latency/setups/voltrus-config.py) | [`setups/nodered-flows.py`](../../bench/e2e-latency/setups/nodered-flows.py) | [`setups/fuxa-project.py`](../../bench/e2e-latency/setups/fuxa-project.py) | [`setups/ignition/`](../../bench/e2e-latency/setups/ignition/) |

- **Tags:** 100 per product. Tag 0 is the probe; tags 1–99 change to random values once a second, so
  every product has traffic besides the probe.
- **Changes:** 100 forced changes per run, 3 runs per product, interleaved (Voltrus, Node-RED, FUXA,
  Ignition, then again), so the products met similar background load in each round.
- **Each product has its own Modbus port** (5502–5505). All products ran for the whole session;
  between its runs a product's device was unreachable and it retried the connection. Every product
  read the register every 50–52 ms on average (the Modbus server counts the reads).
- **CPU and memory** come from the product's cgroup over the measuring window (`cpu.stat`
  `usage_usec`; `memory.current` minus `inactive_file`, as `docker stats` shows), with the poll at
  50 ms and one browser connected.

## Results (second session: Voltrus SCADA 0.57.1)

### Machine change to painted frame, all samples pooled (3 runs × 100 changes per product)

| Product | Samples (missed) | Machine → painted p50 / p95 / p99 | Machine → first read p50 | First read → painted p50 / p95 / p99 |
|---|---|---|---|---|
| Node-RED 4.1.18 + Dashboard 2.0 1.39.0 | 300 (0) | **31 / 53 / 62 ms** | 28 ms | 3 / 12 / 46 ms |
| Voltrus SCADA 0.57.1 | 300 (0) | **33 / 58 / 75 ms** | 26 ms | 5 / 22 / 34 ms |
| FUXA 1.3.6 | 300 (0) | **40 / 62 / 66 ms** | 26 ms | 13 / 18 / 21 ms |
| Ignition 8.3.11 (trial mode), Perspective | 300 (0) | **53 / 98 / 134 ms** | 24 ms | 30 / 67 / 105 ms |

### Per run

| Run | Machine → painted p50 / p95 / p99 ms | Machine → first read p50 | First read → painted p50 / p95 / p99 | Mean time between reads ms | CPU, % of one core | Memory MiB | 1-min load average during the run |
|---|---|---|---|---|---|---|---|
| Voltrus r1 | 33 / 57 / 67 | 27 | 4 / 15 / 34 | 51.5 | 2.20 | 21.6 | 2.6–3.5 |
| Node-RED r1 | 28 / 52 / 54 | 25 | 3 / 5 / 12 | 50.2 | 14.67 | 72.8 | 2.8–3.9 |
| FUXA r1 | 40 / 61 / 64 | 27 | 13 / 15 / 17 | 50.1 | 2.83 | 62.7 | 2.5–3.7 |
| Ignition r1 | 51 / 87 / 122 | 25 | 29 / 45 / 88 | 50.1 | 11.05 | 1063.1 | 2.4–3.6 |
| Voltrus r2 | 33 / 54 / 64 | 26 | 4 / 21 / 26 | 51.6 | 2.33 | 22.6 | 2.9–4.6 |
| Node-RED r2 | 33 / 52 / 62 | 29 | 3 / 7 / 18 | 50.3 | 15.45 | 75.6 | 3.0–4.6 |
| FUXA r2 | 40 / 61 / 63 | 27 | 13 / 14 / 16 | 50.1 | 2.62 | 80.2 | 2.3–3.3 |
| Ignition r2 | 52 / 87 / 115 | 22 | 29 / 48 / 91 | 50.0 | 8.66 | 1110.4 | 1.8–2.1 |
| Voltrus r3 | 34 / 67 / 83 | 26 | 7 / 29 / 53 | 52.1 | 2.52 | 21.9 | 1.8–11.3 |
| Node-RED r3 | 33 / 56 / 160 | 29 | 4 / 24 / 118 | 50.4 | 17.07 | 76.7 | 12.6–18.1 |
| FUXA r3 | 43 / 66 / 67 | 26 | 16 / 20 / 25 | 50.3 | 2.84 | 84.6 | 9.3–15.8 |
| Ignition r3 | 61 / 124 / 146 | 25 | 34 / 87 / 111 | 50.1 | 7.27 | 1025.8 | 19.4–21.8 |

`node bench/e2e-latency/summarize.mjs docs/benchmarks/e2e-latency/2026-12-11-v0.57.1/*-r?.json` prints
both tables from the raw files.

### Where the time goes (medians, pooled)

| | First read → WebSocket message received | Message received → painted |
|---|---|---|
| Voltrus SCADA 0.57.1 | 1 ms | 4 ms (p95 17 ms) |
| Node-RED + Dashboard 2.0 | 1 ms | 2 ms (p95 9 ms) |
| FUXA | 12 ms | 2 ms (p95 6 ms) |
| Ignition, Perspective | 27 ms | 3 ms (p95 10 ms) |

"Received" is the approximation described above.

## Reading

- **Half of every number is the poll.** With a 50 ms poll the change waits 0–50 ms for the next read,
  about 25 ms in the median, whatever the product. A 1 s poll, common in plants, adds 500 ms in the
  median and makes every difference below that invisible.
- **Node-RED + Dashboard 2.0 was the fastest in the median (31 ms), Voltrus 2 ms behind (33 ms).**
  FUXA had the tightest tail (p99 66 ms). Ignition was the slowest (53 ms in the median): about
  27 ms pass between its driver's read and the message to the Perspective session, inside its tag and
  OPC UA pipeline.
- **FUXA waits about 10 ms after each read** before it publishes (its device `delay` setting, 10 ms by
  default), which is most of the 12 ms between read and message.
- **The third round met more background load** (load average 9–22 on 12 threads) and the p99 of
  Voltrus, Node-RED and Ignition rose in it; Node-RED's 160 ms p99 is from that run.
- **Cost while doing this** (50 ms poll, one browser connected): Voltrus 2.2–2.5 % of one core and
  22 MiB, FUXA 2.6–2.8 % and 63–85 MiB, Node-RED 15–17 % and 73–77 MiB, Ignition 7–11 % and
  1.0–1.1 GiB.

## Before the fix (first session: Voltrus SCADA 0.56.2)

The first session measured Voltrus 0.56.2, Node-RED and FUXA with the same method. Voltrus was the
slowest of the three in the median, and almost all of its own time was in the browser: about 18 ms
from the WebSocket message to the painted tile, against about 2 ms for the other two. Each poll
re-sends every tag, and every one of the 100 cards re-rendered and redrew its sparkline before the
frame that showed the one changed value. Voltrus 0.57.1 (VoltrusID/voltrus-scada#93) re-renders a
card only when its value, quality or status changes and draws the sparklines right after that frame,
at most 4 times a second per card.

| | Voltrus 0.56.2 (first session) | Voltrus 0.57.1 (second session) |
|---|---|---|
| Machine → painted p50 / p95 / p99 | 43 / 74 / 80 ms | 33 / 58 / 75 ms |
| Message received → painted p50 / p95 / p99 | 18 / 32 / 40 ms | 4 / 17 / 29 ms |

First session, pooled (raw files in [`e2e-latency/2026-12-11/`](e2e-latency/2026-12-11/)):

| Product | Samples (missed) | Machine → painted p50 / p95 / p99 | First read → painted p50 / p95 / p99 | CPU, % of one core | Memory MiB |
|---|---|---|---|---|---|
| Voltrus SCADA 0.56.2 | 300 (0) | 43 / 74 / 80 ms | 18 / 33 / 41 ms | 2.1–2.5 | 18 |
| Node-RED + Dashboard 2.0 | 300 (0) | 30 / 57 / 101 ms | 3 / 20 / 78 ms | 15–17 | 89–92 |
| FUXA 1.3.6 | 300 (0) | 40 / 61 / 65 ms | 13 / 16 / 18 ms | 2.2–2.7 | 94–106 |

## Footprint

Same machine and the same setups. Raw numbers:
[`idle-*.json`](e2e-latency/2026-12-11-v0.57.1/) and
[`start-and-disk.json`](e2e-latency/2026-12-11-v0.57.1/start-and-disk.json).

| | Voltrus SCADA 0.57.1 | Node-RED 4.1.18 + Dashboard 2.0 | FUXA 1.3.6 | Ignition 8.3.11 (trial mode) |
|---|---|---|---|---|
| Idle: 100 tags polled every 1 s, no browser, 60 s window after 120 s | 0.30 % of one core, 20–21 MiB | 0.49 %, 67–72 MiB | 0.09 %, 79–80 MiB | 2.1 %, 1.0 GiB |
| During the latency test: 100 tags every 50 ms, one browser | 2.2–2.5 %, 22 MiB | 15–17 %, 73–77 MiB | 2.6–2.8 %, 63–85 MiB | 7–11 %, 1.0–1.1 GiB |
| Download | 27.0 MB release tarball | npm packages (no single download) | 222 MB compressed image (linux/amd64) | 2.10 GB compressed image (linux/amd64) |
| On disk | 78 MB (one 77 MB binary with the web UI inside) | 223 MB `node_modules` plus the Node.js runtime (66 MB) | 937 MB image | 4.44 GB image |
| Start to the operator page answering | 0.25 s first start (new database), 0.11–0.23 s restart | 1.04–1.17 s | 1.1–2.3 s (`docker start` of an existing container) | 31–67 s (`docker start`, until the gateway runs and the Perspective page answers) |

- CPU and memory are the product's cgroup: Voltrus and Node-RED in a `systemd-run --user --scope` of
  their own, FUXA and Ignition in their containers. Memory is `memory.current` minus `inactive_file`.
- The idle runs came right after the latency runs, in the order Voltrus, Node-RED, FUXA, Ignition.
  Ignition's idle memory was 714–723 MiB in a run on a freshly started gateway earlier the same
  evening, and 1.0 GiB here, after the latency runs. The Voltrus idle window met a load average
  of 19 on the host; the others 2–6.
- "Start" is the start command to the first HTTP 200 of the page measured above, polled every 10 ms
  (Ignition: 50 ms); five starts each (Ignition three), a first start for Voltrus on a new database.
  It is not the time to the first value on screen. Node-RED's and FUXA's start times are from the
  first session.
- The [earlier footprint report](../footprint.md) (2026-11-24/25) measured a different project by
  another method; its numbers are not combined with these.

## Threats to validity

- **One laptop that was also doing other work.** Other builds and containers ran during both
  sessions; the 1-min load average is recorded for every run (1.8 to 30 on 12 threads). Runs were
  interleaved so each product met similar conditions, but some rounds met more load than others.
- **Headless Chromium.** There is no display: on a real monitor the painted frame is shown at the
  next screen refresh, up to 16.7 ms later at 60 Hz, for every product alike.
- **One page per product, 100 tags.** Each product's page is the plain one: Voltrus' default Grid
  dashboard (a tile with a sparkline per tag), a Dashboard 2.0 page of `ui-text` widgets, a FUXA
  view of value widgets, a Perspective view of label tiles. Process screens with symbols and trends
  draw more and are not measured here.
- **Ignition ran in trial mode**, its documented evaluation mode, with the default settings apart from
  the 50 ms tag group. It was set up through its gateway API and resource files rather than the
  Designer; [`setups/ignition/`](../../bench/e2e-latency/setups/ignition/) holds every file. Its
  licence (Master Software License Agreement, 2025-07-30) has no clause on publishing benchmark
  results.
- **The harness is our own.** It is published with the product setups, so anyone can rerun it and
  check the setups of products other than ours.
- **node-red-contrib-modbus 5.26.0** (April 2023) is older than the newest release, because later
  releases download a dependency from outside the npm registry, which this machine's npm policy
  refuses.
- **Rapid SCADA was not measured.** Its projects are made in the Administrator application; we did not
  have a setup with a 50 ms poll and a web view that we could check, so it is left out rather than
  estimated.

## How to reproduce

See [`bench/e2e-latency/README.md`](../../bench/e2e-latency/README.md). The order used here, for each
of three rounds: Voltrus, Node-RED, FUXA, Ignition, 100 changes each, with `--cgroup` pointing at the
product's cgroup. Raw results: [`e2e-latency/2026-12-11-v0.57.1/`](e2e-latency/2026-12-11-v0.57.1/)
and [`e2e-latency/2026-12-11/`](e2e-latency/2026-12-11/).

