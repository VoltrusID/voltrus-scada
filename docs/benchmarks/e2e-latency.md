# Machine change to painted frame: Voltrus SCADA, Node-RED + Dashboard 2.0 and FUXA

Measured on 2026-12-11 on one laptop. The harness, the product setups and every raw result are in
this repository: [`bench/e2e-latency/`](../../bench/e2e-latency/README.md) and
[`e2e-latency/2026-12-11/`](e2e-latency/2026-12-11/).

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

## Setup

```
date:      2026-12-11, 19:55–20:45 WIB (UTC+7)
host:      AMD Ryzen 5 PRO 4650U (6 cores, 12 threads), 31 GiB RAM, Arch Linux, kernel 7.2.11, governor schedutil
browser:   chrome-headless-shell 159.0.8154.6 (Playwright build 1255), viewport 1920 × 1080, driven by playwright-core 1.66.0
harness:   bench/e2e-latency at the commit of this report, Node.js 26.12.0
```

| | Voltrus SCADA | Node-RED + Dashboard 2.0 | FUXA |
|---|---|---|---|
| Version | Core v0.56.2, the released Linux x86_64 binary (SHA-256 checked) | node-red 4.1.18, @flowfuse/node-red-dashboard 1.39.0, node-red-contrib-modbus 5.26.0, on Node.js 26.12.0 | 1.3.6-3120, `frangoteam/fuxa:latest` (image created 2026-12-09, digest `sha256:5c6e8d28…`), its `modbus-serial` plugin installed through the plugin API (the Settings › Plugins action) |
| Runs as | one process, `systemd-run --user --scope` | one Node.js process, `systemd-run --user --scope` | one Docker container, host network |
| Device | one Modbus TCP device, unit 1, holding registers 0–99 as 100 uint16 tags, polled every 50 ms | `modbus-read` node: 100 holding registers in one read every 50 ms, a function node splits them | one Modbus TCP device, 100 UInt16 tags, polling 50 ms (a choice in its device dialog) |
| Page measured | Overview, Grid view: the dashboard an operator sees after sign-in, one tile per tag | `/dashboard/page1`, one `ui-text` widget per tag | the start view, one value widget per tag |
| Config | [`setups/voltrus-config.py`](../../bench/e2e-latency/setups/voltrus-config.py) | [`setups/nodered-flows.py`](../../bench/e2e-latency/setups/nodered-flows.py) | [`setups/fuxa-project.py`](../../bench/e2e-latency/setups/fuxa-project.py) |

- **Tags:** 100 per product. Tag 0 is the probe; tags 1–99 change to random values once a second, so
  every product has traffic besides the probe.
- **Changes:** 100 forced changes per run, 3 runs per product, interleaved (Voltrus, Node-RED, FUXA,
  then again), so the products met similar background load in each round.
- **Each product has its own Modbus port** (5502, 5503, 5504). The three products ran for the whole
  session; between its runs a product's device was unreachable and it retried the connection.
- **CPU and memory** come from the product's cgroup over the measuring window (`cpu.stat`
  `usage_usec`; `memory.current` minus `inactive_file`, as `docker stats` shows), with the poll at
  50 ms and one browser connected.

## Results

### Machine change to painted frame, all samples pooled (3 runs × 100 changes per product)

| Product | Samples (missed) | Machine → painted p50 / p95 / p99 | Machine → first read p50 | First read → painted p50 / p95 / p99 |
|---|---|---|---|---|
| Voltrus SCADA 0.56.2 | 300 (0) | **43 / 74 / 80 ms** | 25 ms | 18 / 33 / 41 ms |
| Node-RED 4.1.18 + Dashboard 2.0 1.39.0 | 300 (0) | **30 / 57 / 101 ms** | 25 ms | 3 / 20 / 78 ms |
| FUXA 1.3.6 | 300 (0) | **40 / 61 / 65 ms** | 26 ms | 13 / 16 / 18 ms |

### Per run

| Run | Machine → painted p50 / p95 / p99 ms | Machine → first read p50 | First read → painted p50 / p95 / p99 | Mean time between reads ms | CPU, % of one core | Memory MiB | 1-min load average during the run |
|---|---|---|---|---|---|---|---|
| Voltrus r1 | 50 / 77 / 82 | 26 | 22 / 33 / 71 | 52.2 | 2.49 | 17.7 | 7.6–20.7 |
| Node-RED r1 | 34 / 92 / 140 | 26 | 7 / 64 / 114 | 50.5 | 16.89 | 89.2 | 23.1–29.6 |
| FUXA r1 | 36 / 62 / 66 | 23 | 13 / 18 / 25 | 50.1 | 2.74 | 93.6 | 14.2–28.7 |
| Voltrus r2 | 42 / 72 / 82 | 25 | 17 / 31 / 41 | 51.6 | 2.13 | 17.8 | 5.5–11.1 |
| Node-RED r2 | 31 / 53 / 59 | 26 | 3 / 11 / 20 | 50.2 | 15.74 | 91.9 | 4.4–6.6 |
| FUXA r2 | 42 / 61 / 64 | 30 | 13 / 15 / 16 | 50.1 | 2.32 | 105.8 | 2.5–3.4 |
| Voltrus r3 | 41 / 71 / 78 | 24 | 16 / 34 / 41 | 51.6 | 2.18 | 17.5 | 3.2–4.3 |
| Node-RED r3 | 28 / 50 / 55 | 24 | 3 / 4 / 17 | 50.3 | 15.04 | 90.7 | 3.5–4.3 |
| FUXA r3 | 39 / 62 / 65 | 26 | 13 / 15 / 17 | 50.1 | 2.23 | 96.6 | 3.3–4.3 |

`node bench/e2e-latency/summarize.mjs docs/benchmarks/e2e-latency/2026-12-11/*-r?.json` prints both
tables from the raw files.

### Where the time goes (medians, pooled)

| | First read → WebSocket message received | Message received → painted |
|---|---|---|
| Voltrus SCADA | 1 ms | 18 ms (p95 32 ms) |
| Node-RED + Dashboard 2.0 | 1 ms | 2 ms (p95 18 ms) |
| FUXA | 11 ms | 2 ms (p95 4 ms) |

"Received" is the approximation described above.

## Reading

- **Half of every number is the poll.** With a 50 ms poll the change waits 0–50 ms for the next read,
  25 ms in the median, whatever the product. A 1 s poll, common in plants, adds 500 ms in the median
  and makes every difference below that invisible.
- **Node-RED + Dashboard 2.0 was the fastest in the median (30 ms), Voltrus the slowest (43 ms).**
  FUXA had the tightest tail (p99 65 ms). Node-RED's tail was the widest: its first run met the
  heaviest background load of the session (load average up to 30 on 12 threads) and reached p99 140
  ms; in the two quieter runs its p99 was 55–59 ms.
- **Voltrus' server path is about 1 ms**, from the read to the WebSocket message. Its own time is in
  the browser: about 18 ms in the median from the message to the painted tile on the Grid dashboard,
  against about 2 ms for Node-RED's and FUXA's pages. That page draws a tile with a live trend for
  each of the 100 tags (a sparkline). That is where Voltrus has room to improve.
- **FUXA waits about 10 ms after each read** before it publishes (its device `delay` setting, 10 ms by
  default), which is the 11 ms between read and message.
- **Cost while doing this** (50 ms poll, one browser connected): Voltrus 2.1–2.5 % of one core and
  18 MiB, FUXA 2.2–2.7 % and 94–106 MiB, Node-RED 15–17 % and 89–92 MiB.

## Footprint

Same machine and session, same three setups. Raw numbers:
[`idle-*.json`](e2e-latency/2026-12-11/) and
[`start-and-disk.json`](e2e-latency/2026-12-11/start-and-disk.json).

| | Voltrus SCADA 0.56.2 | Node-RED 4.1.18 + Dashboard 2.0 | FUXA 1.3.6 |
|---|---|---|---|
| Idle: 100 tags polled every 1 s, no browser, 60 s window after 120 s | 0.23 % of one core, 20–22 MiB | 0.50 %, 68–72 MiB | 0.12 %, 54 MiB |
| Under the latency test: 100 tags every 50 ms, one browser | 2.1–2.5 %, 18 MiB | 15–17 %, 89–92 MiB | 2.2–2.7 %, 94–106 MiB |
| Download | 26.8 MB release tarball | npm packages (no single download) | 222 MB compressed image (linux/amd64) |
| On disk | 78 MB (one 76 MB binary with the web UI inside) | 223 MB `node_modules` plus the Node.js runtime (66 MB) | 937 MB image |
| Start to the operator page answering | 0.21 s first start (new database), 0.08–0.10 s restart | 1.04–1.17 s | 1.1–2.3 s (`docker start` of an existing container) |

- CPU and memory are the product's cgroup: Voltrus and Node-RED in a `systemd-run --user --scope` of
  their own, FUXA in its container. Memory is `memory.current` minus `inactive_file`.
- "Start" is the start command to the first HTTP 200 of the page measured above, polled every 10 ms;
  five starts each, a first start for Voltrus on a new database. It is not the time to the first value
  on screen.
- The idle FUXA window met a load average of 22 on the host; the others 2–3. CPU of an idle product is
  small enough that the host's load moves it.
- The [earlier footprint report](../footprint.md) (2026-11-24/25) measured a different project, with
  more products, by another method; its numbers are not combined with these.

## Threats to validity

- **One laptop that was also doing other work.** Other builds and containers ran during the session;
  the 1-min load average is recorded for every run (2.5 to 30 on 12 threads). Runs were interleaved so
  each product met the same conditions, but the first round met more load than the others.
- **Headless Chromium.** There is no display: on a real monitor the painted frame is shown at the
  next screen refresh, up to 16.7 ms later at 60 Hz, for every product alike.
- **One page per product, 100 tags.** Each product's page is the plain one: Voltrus' default Grid
  dashboard, a Dashboard 2.0 page of `ui-text` widgets, a FUXA view of value widgets. Process
  screens with symbols and trends draw more and are not measured here.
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
of three rounds: Voltrus, Node-RED, FUXA, 100 changes each, with `--cgroup` pointing at the product's
cgroup. The raw results of this report are in [`e2e-latency/2026-12-11/`](e2e-latency/2026-12-11/).

