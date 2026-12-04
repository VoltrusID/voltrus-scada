# OPC UA subscription ingest on one CPU core: Voltrus and three open-source clients

Technical report, measured 2026-11-29 and 2026-11-30. Laptop with a 1-core limit, not a
Raspberry Pi: no number here is a Pi result.

## Abstract

We measured what it costs to receive OPC UA data changes from one server with
many monitored items, under a limit of one CPU core and 512 MiB of memory, for
Voltrus SCADA and three widely used open-source ingest clients: Python
`asyncua`, `node-opcua` (the library under Node-RED's OPC UA nodes) and
Telegraf's `opcua_listener` (gopcua). All four subscribe to the same simulated
server with the same subscription settings. We report the share of changes
delivered, user-space instructions per change, CPU time, resident memory and
simulator-to-client latency, as medians of three runs, at 1,000, 10,000 and
50,000 tags changing 10 % per second and at 10,000 tags changing 100 % every
100 ms.

Every client delivered every change at 1,000 changes/s (10,000 tags) and at
5,000 changes/s (50,000 tags). The difference is cost. Voltrus spends about
4,100 instructions per change on ingest into its live cache, the cheapest
figure measured: node-opcua needs 19,000–32,000, Telegraf 32,000–38,000 and
asyncua 142,000–151,000. With its 5 s historian/alarm/deadband cycle switched
on, as shipped, Voltrus costs 87,000–101,000 instructions per change at 1 s
rates. That cycle grows with the number of tags (about 40,000 instructions
per tag per cycle, changed or not) and is 95 % of Voltrus' CPU time at 50,000
tags (16 % of one core against 0.8 % without it). At 10,000 tags changing
every 100 ms (100,000 changes/s) Voltrus delivered 99.8 % by the time-window
count, at 10–12 % of one core with a p99 latency of 90–128 ms. That 0.2 % is
the window's error, not a loss: an exact per-tick count of every change
(section 8) found none missing. Section 8 also measures PR #55, which stores and
evaluates only what changed in the 5 s cycle: 43 % fewer cycle instructions
per change at 1 s rates, 14.6 → 5.8 % of one core at 50,000 tags. node-opcua delivered 100 % at 55 %, and
asyncua 24–55 %, pinned at the 1-core limit. Telegraf completed none of its
six runs: its memory reached the 512 MiB limit. The musl build as shipped stays under 64 MiB
RSS at 10,000 tags (53 MiB at the end of the window, 59 MiB peak) and kept
working under a hard 64 MiB limit. Before this branch's project-import change
its peak was 86 MiB, and it was OOM-killed under the same limit in 3 of 3
runs.

## 1. Question

How many tags can a small edge box take from one OPC UA server, and what does
each value cost? Voltrus targets 10,000 tags at 1 s on a Raspberry Pi 4/5
within 15 % of one core and 64 MiB of RSS. No Pi was available, so the
question here is narrower: on one x86 core, how does Voltrus' ingest compare
with the clients people commonly use for the same job, and where does
Voltrus' memory go?

## 2. Setup

### Hardware and software

```
date: 2026-11-29T14:35Z (reps 1–2, first run of rep 3); 2026-11-30 (rest of rep 3, the 64 MiB runs)
commit: d4539ba (harness); Voltrus binaries built from 8ee5522, the same binaries for every run
cpu: AMD Ryzen 5 PRO 4650U with Radeon Graphics, 12 logical CPUs (a laptop)
kernel: 7.2.11-arch1-1
governor: schedutil
memory: 31303 MiB
rustc: rustc 1.100.0 (0ef1bc386 2026-11-09)
zig: 0.14.1
systemd: systemd 262 (262.1-1-arch)
python (harness): Python 3.14.8
client: asyncua 2.1.0 (Python 3.14.8)
client: node-opcua-client 2.160.0 (Node.js v26.12.0)
client: Telegraf 1.40.4 (git: HEAD@c1b3d7f7)
limits: CPUQuota=100% MemoryMax=512M MemorySwapMax=0 (measured process only)
runs: REPEATS=3 WARMUP=20 WINDOW=60
```

The Voltrus binaries were built from commit 8ee5522 (this branch's import
change, section 4.3); later commits change only the benchmark harness and the
simulator's logging. `musl` is the `x86_64-unknown-linux-musl` release build
as shipped (here built with `cargo zigbuild`; the release workflow uses
musl-tools and clang), `glibc` a plain `cargo build --release` with the
counting allocator (`--features alloc-count`) used for allocations per value.
Neither changes `[profile.release]`.

### Server

`opcua-sim` (in this repository, async-opcua 0.18 server, security mode None,
on the same machine) serves N Double variables `ns=2;s=Bench.T000000`... and
changes P % of them every M ms, a window that moves on so every tag changes in
turn. In the same notification batch it writes `Bench.SendTime`, the tick's
wall-clock send time in Unix ms. Server limits are raised for the benchmark (no
cap on items per subscription or message size); MaxMonitoredItemsPerCall stays
at its default of 1,000.

### Clients and their settings

Every client monitors `Bench.SendTime` plus N − 1 data tags in one
subscription:

| Setting | Value (all clients) |
|---|---|
| Publishing interval | M ms (1,000 or 100) |
| Sampling interval | M ms |
| Queue size, discard oldest | 10, yes |
| Lifetime / keep-alive count | 90 / 30 (Telegraf: library defaults) |
| Max notifications per publish | 5,000 (Telegraf: library default, no option) |
| Items per CreateMonitoredItems call | server's MaxMonitoredItemsPerCall, at most 1,000 |
| Timestamps | source (asyncua: both, its fixed choice) |
| Security | None, anonymous |

| Client | Version | Subscription path | What it does with each value |
|---|---|---|---|
| Voltrus (musl, glibc) | 0.53.0 at 8ee5522 | its OPC UA poller, devices imported and started through the REST API | per-tag feed → live cache merge; every 5 s (`persist_interval_secs`) the historian writes every tag to SQLite and alarm, OEE and deadband evaluation read every snapshot; flow engine and WebSocket hub idle (no browser) |
| Voltrus, historian/alarm cycle off | same glibc build, `persist_interval_secs: 86400` | same | live cache only: the 5 s cycle does not run inside the window |
| Python asyncua | 2.1.0, Python 3.14.8 | `Client.create_subscription(params, handler)` and `subscribe_data_change` (the documented callback style) | handler counts the value |
| node-opcua | node-opcua-client 2.160.0 (the version node-red-contrib-opcua 0.2.355 depends on), Node.js 26.12 | `ClientSubscription.create` + `monitorItems` (ClientMonitoredItemGroup), `changed` event | handler counts the value |
| Telegraf (file output) | 1.40.4, gopcua 0.9.1 | `inputs.opcua_listener` with one node group | each value becomes a metric, serialised as InfluxDB line protocol to stdout (counted outside the process) |
| Telegraf (discard output) | same | same | each value becomes a metric sent to `outputs.discard`; counted from Telegraf's debug log |

Voltrus does more per value than the baselines: it keeps a live cache per tag
that the HMI, alarms and flows read, and its 5 s cycle stores and evaluates
every tag. The baselines only decode and count (Telegraf also turns each value
into a metric). The "historian/alarm cycle off" row is the closest like-for-like
figure for Voltrus. Telegraf's agent is set to flush every 100 ms with batches
of 5,000 and a buffer of 5 million metrics, so that the output never decides
what is delivered within a run; its latency includes up to one flush interval.

### Limits

Only the measured process (Voltrus or the baseline client) is limited, by
running it in a systemd user scope: `CPUQuota=100%` (one core's worth of CPU
time per scheduling period, spread over any cores), `MemoryMax=512M`,
`MemorySwapMax=0`. The simulator, the harness and the Telegraf sink run in
scopes of their own without limits, so a busy machine cannot starve them; the
simulator's real tick count is checked in every run ("sim ticks %").

## 3. Method

One run (`scenarios/opcua-bench/bench.py`): start the simulator, start the
client under `perfcount.py`, wait until all monitored items are created (for
Telegraf, until every tag has delivered a value), warm up 20 s, then measure a
60 s window that starts and ends on the client's once-a-second counter line.

| Metric | Definition |
|---|---|
| delivered % | values the client received in the window ÷ changes the simulator sent to monitored tags in it (from its once-a-second tick count); the window edges allow about ±2 % |
| instructions per change | user-space instructions retired by the client process and all its threads over the window (`perf_event_open`, counters enabled and disabled by signal), ÷ changes the simulator made per second × window. The comparable figure: it hardly moves with machine load or clock speed |
| CPU % of one core | task clock of the process over the window ÷ window length |
| RSS | at the end of the window (VmRSS), its anonymous part (RssAnon: heap and stacks; the rest is mostly the executable's mapped pages), and the peak over the whole run (VmHWM, including start-up and Voltrus' project import) |
| latency p50/p99 | client receive time minus the `SendTime` value, one sample per tick (about 60 at 1 s, 600 at 100 ms) |
| allocations per value | Voltrus glibc build only: heap allocations in the window ÷ values delivered |

Each of the seven client variants ran three times in each of the four cells,
in round-robin order (repeat, cell, client) so that a period of load on the
machine falls on every client about equally. Tables give the median of the
completed runs and the min–max of instructions per change; a run killed at the
memory limit is listed as such.

## 4. Results

### 1,000 tags, 1,000 ms, 10 % change per tick

| Client | delivered % | sim ticks % | instr/change (median) | instr/change (min–max) | CPU % of one core | RSS MiB, end of window | of which anonymous | peak RSS MiB | latency p50 ms | latency p99 ms | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Voltrus, musl (as shipped) | 100.0 | 100.0 | 101,076 | 93,784–101,311 | 0.5 | 45 | 15 | 52 | 507 | 911 | 3 |
| Voltrus, glibc | 100.0 | 100.0 | 88,274 | 88,046–88,354 | 0.4 | 70 | 36 | 70 | 506 | 907 | 3 |
| Voltrus, glibc, historian/alarm cycle off | 101.7 | 100.0 | 10,498 | 10,430–10,566 | 0.2 | 70 | 35 | 70 | 422 | 916 | 3 |
| Python asyncua | 101.7 | 99.7 | 150,145 | 147,757–150,744 | 0.6 | 57 | 39 | 57 | 521 | 1,025 | 3 |
| node-opcua | 100.0 | 99.8 | 31,949 | 31,768–32,346 | 0.2 | 111 | 57 | 117 | 609 | 1,011 | 3 |
| Telegraf (file output) | 101.7 | 100.0 | 33,354 | 32,983–33,491 | 0.7 | 176 | 49 | 176 | 540 | 1,070 | 3 |
| Telegraf (discard output) | 100.0 | 100.0 | 31,950 | 31,909–32,211 | 0.7 | 170 | 47 | 170 | – | – | 3 |

### 10,000 tags, 1,000 ms, 10 % change per tick

| Client | delivered % | sim ticks % | instr/change (median) | instr/change (min–max) | CPU % of one core | RSS MiB, end of window | of which anonymous | peak RSS MiB | latency p50 ms | latency p99 ms | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Voltrus, musl (as shipped) | 101.7 | 98.3 | 98,638 | 93,053–98,692 | 2.8 | 53 | 23 | 59 | 510 | 912 | 3 |
| Voltrus, musl, MemoryMax=64M | 98.3 | 101.7 | 98,546 | 98,287–98,711 | 2.8 | 34 | 24 | 50 | 507 | 910 | 3 |
| Voltrus main before this branch, musl | 100.0 | 100.0 | 98,616 | 98,556–98,649 | 2.9 | 52 | 24 | 86 | 512 | 909 | 3 |
| Voltrus main before this branch, musl, MemoryMax=64M | measured process ended during the run (3/3 runs) | | | | | | | | | | |
| Voltrus, glibc | 100.0 | 100.0 | 86,745 | 86,718–86,764 | 2.4 | 87 | 54 | 87 | 508 | 909 | 3 |
| Voltrus, glibc, historian/alarm cycle off | 100.0 | 100.0 | 4,152 | 4,135–4,175 | 0.3 | 85 | 52 | 86 | 509 | 909 | 3 |
| Python asyncua | 100.0 | 99.7 | 142,414 | 142,242–142,466 | 3.7 | 68 | 51 | 69 | 532 | 1,070 | 3 |
| node-opcua | 98.3 | 99.9 | 19,290 | 19,104–23,961 | 0.8 | 120 | 65 | 125 | 513 | 1,015 | 3 |
| Telegraf (file output) | 100.0 | 100.0 | 37,664 | 37,121–38,080 | 2.5 | 251 | 124 | 251 | 591 | 1,061 | 3 |
| Telegraf (discard output) | 100.0 | 100.0 | 35,874 | 35,803–36,086 | 2.5 | 254 | 129 | 254 | – | – | 3 |

### 50,000 tags, 1,000 ms, 10 % change per tick

| Client | delivered % | sim ticks % | instr/change (median) | instr/change (min–max) | CPU % of one core | RSS MiB, end of window | of which anonymous | peak RSS MiB | latency p50 ms | latency p99 ms | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Voltrus, musl (as shipped) | 100.0 | 100.0 | 100,452 | 97,237–100,710 | 16.7 | 85 | 55 | 146 | 518 | 922 | 3 |
| Voltrus, glibc | 100.0 | 100.0 | 88,991 | 88,929–88,999 | 16.2 | 227 | 192 | 227 | 417 | 914 | 3 |
| Voltrus, glibc, historian/alarm cycle off | 100.0 | 100.0 | 4,091 | 3,686–4,095 | 0.8 | 207 | 173 | 207 | 510 | 916 | 3 |
| Python asyncua | 101.7 | 99.4 | 151,096 | 150,861–151,485 | 14.8 | 101 | 83 | 101 | 568 | 1,243 | 3 |
| node-opcua | 98.3 | 101.5 | 31,165 | 31,067–31,368 | 4.5 | 159 | 104 | 165 | 526 | 1,108 | 3 |
| Telegraf (file output) | 100.0 | 100.0 | 36,431 | 33,501–36,874 | 9.6 | 372 | 248 | 412 | 741 | 1,201 | 3 |
| Telegraf (discard output) | 100.0 | 100.0 | 34,620 | 34,536–36,957 | 10.2 | 356 | 230 | 409 | – | – | 3 |

### 10,000 tags, 100 ms, 100 % change per tick

| Client | delivered % | sim ticks % | instr/change (median) | instr/change (min–max) | CPU % of one core | RSS MiB, end of window | of which anonymous | peak RSS MiB | latency p50 ms | latency p99 ms | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Voltrus, musl (as shipped) | 99.8 | 100.2 | 3,355 | 3,290–3,364 | 11.7 | 53 | 24 | 59 | 30 | 128 | 3 |
| Voltrus, glibc | 99.7 | 100.2 | 3,149 | 3,132–3,151 | 10.3 | 86 | 52 | 86 | 30 | 90 | 3 |
| Voltrus, glibc, historian/alarm cycle off | 99.8 | 100.0 | 2,315 | 2,310–2,325 | 9.0 | 87 | 53 | 87 | 38 | 117 | 3 |
| Python asyncua | 29.5 | 99.2 | 42,535 | 35,302–79,023 | 95.8 | 72 | 54 | 72 | 1,177 | 1,406 | 3 |
| node-opcua | 100.3 | 99.4 | 20,216 | 20,143–20,222 | 54.7 | 136 | 81 | 138 | 111 | 238 | 3 |
| Telegraf (file output) | killed or stalled at the memory limit (3/3 runs) | | | | | | | | | | |
| Telegraf (discard output) | killed at the memory limit (3/3 runs) | | | | | | | | | | |

### Allocations per value delivered (Voltrus glibc build, counting allocator)

| Cell | allocs/value |
|---|---|
| 1,000 tags, 1,000 ms, 10 % | 19.06 |
| 10,000 tags, 1,000 ms, 10 % | 18.38 |
| 50,000 tags, 1,000 ms, 10 % | 18.66 |
| 10,000 tags, 100 ms, 100 % | 0.26 |

![CPU time at 10,000 tags](opcua-ingest/cpu-10k.svg)

![Memory at 10,000 tags](opcua-ingest/rss-10k.svg)

### 4.1 Ingest cost

At 1 s rates all seven variants delivered every change (delivered % within the
±2 % window-edge tolerance). With the historian/alarm cycle off, Voltrus took
4,152 instructions per change at 10,000 tags and 4,091 at 50,000: a fifth to
an eighth of node-opcua (19,290 and 31,165), a ninth of Telegraf (34,620–37,664)
and a thirty-fifth of asyncua (142,414–151,096). At 1,000 tags its figure is
10,498, because fixed per-second work (timers, the once-a-second counters)
is spread over only 100 changes per second.

With the cycle on, as shipped, Voltrus costs 86,745 (glibc) to 98,638 (musl)
instructions per change at 10,000 tags. That puts it below asyncua but above
node-opcua and Telegraf. The cost comes from the cycle, not from ingest:

| Cell | instr/change, cycle on (glibc) | cycle off | difference × changes/s | per 5 s cycle | per tag per cycle |
|---|---|---|---|---|---|
| 1,000 tags, 1 s, 10 % | 88,274 | 10,498 | 7.8 M/s | 39 M | 39,000 |
| 10,000 tags, 1 s, 10 % | 86,745 | 4,152 | 82.6 M/s | 413 M | 41,000 |
| 50,000 tags, 1 s, 10 % | 88,991 | 4,091 | 424.5 M/s | 2,123 M | 42,000 |
| 10,000 tags, 100 ms, 100 % | 3,149 | 2,315 | 83.4 M/s | 417 M | 42,000 |

The cycle costs about the same per tag whether 1,000 or 100,000 values change
per second (the 10,000-tag rows: 82.6 M and 83.4 M instructions per second).
So it grows with the number of configured tags, not with the number of
changes, and its share falls as change rates rise: at 100,000 changes/s it
adds 36 % to ingest, at 1,000 changes/s twentyfold.

### 4.2 At 100,000 changes per second

At 10,000 tags changing every 100 ms, Voltrus delivered 99.7–99.8 % (all three
builds; within the window's ±2 %, and an exact count in section 8 found every
change delivered) at 9–12 % of one core, with a median latency of 30–38 ms and a p99 of
90–128 ms. node-opcua delivered 100.3 % at 54.7 % of one core, p99 238 ms.
asyncua used the whole 1-core limit (90–100 %) and delivered 54.9 % in the
run on an idle machine and 24–30 % in the two runs that met other load (1-min
load average 19–27). Its median of 29.5 % is a load-sensitive figure, but it
falls far short in every run. Its latency (p50 1.2 s) is that backlog. Neither
Telegraf variant completed a run: of six, four were killed by the cgroup
OOM killer at 512 MiB, one stalled at the limit delivering nothing, and one
ended before the window. The metric buffer grows faster than the outputs
drain it.

At 1 s publishing intervals every client shows a p50 of about 500 ms and a
p99 of about 910 ms. That is where in the publishing interval a change falls,
not the client: latency only tells the clients apart at 100 ms.

### 4.3 Where Voltrus' memory goes at 10,000 tags

| Build | RSS, end of window | anonymous | peak RSS (VmHWM) | under MemoryMax=64M |
|---|---|---|---|---|
| musl, this branch (8ee5522) | 53 MiB | 23 MiB | 59 MiB | ran, 3 of 3: 98.3 % delivered, 34 MiB at the end of the window, 50 MiB peak |
| musl, main before this branch | 52 MiB | 24 MiB | 86 MiB | OOM-killed by the kernel, 3 of 3 (anon-rss 60 MiB at the kill; the harness logs it as "ended during the run") |
| glibc, this branch (counting allocator) | 87 MiB | 54 MiB | 87 MiB | not run |

Steady state is the same before and after this branch. The import change
removes the peak: importing the 10,000-tag project used to copy the whole
YAML document several times (peak heap 56 → 31 MiB in the unit measurement of
8ee5522). Here that shows as a peak RSS of 86 → 59 MiB, and as the difference
between surviving the 64 MiB limit or not. Under the limit the kernel takes
back file-backed pages of the executable (30 → 10–15 MiB) without any loss of
delivery.

The glibc build holds about 30 MiB more anonymous memory than the musl build
at 10,000 tags (54 vs 23 MiB) and 137 MiB more at 50,000 (192 vs 55 MiB). Its
counting allocator only forwards to the system allocator, so the gap comes
from the C library's malloc, not from Voltrus' data. We have not measured why
(glibc's per-thread arenas and their retained free memory are the likely
cause). Section 5.2 has the next step. Shipped builds are musl.

## 5. Next optimisations

### 5.1 The 5 s historian/alarm/OEE/deadband cycle

At 50,000 tags the cycle is 95 % of Voltrus' CPU time: 16.2 % of one core
with it, 0.8 % without, about 42,000 instructions per tag every 5 s whether
the tag changed or not (section 4.1). At the 10 % change rate measured here,
half the tags have not changed since the previous 5 s cycle (each tag changes
every 10 s). Section 8 has what candidates 1–3 below did. In
`src/app.rs`, each cycle currently

- copies every snapshot out of the cache (`cache.get_all()`),
- loads every data source from SQLite and parses each one's
  `source_config` JSON for its deadband rule, then parses it again in
  `alarm_eval::resolve` and `Thresholds::of`,
- writes a historian row for every tag (`insert_batch`; the deadband filter
  drops some),
- and for every tag with no alarm condition calls
  `storage.resolve_active_alarms`, one `spawn_blocking` SQLite query per
  tag, even when the tag has no limits and no open alarm.

Candidates, roughly in order of expected effect. Each needs measuring with
the study's 50,000-tag cell (cycle on vs off) before and after:

1. Resolve alarms only for tags that have an unresolved alarm (one query per
   cycle for that set, instead of one query per tag).
2. Evaluate and persist only tags whose value or quality changed since the
   previous cycle (the cache already knows per-metric timestamps), keeping a
   periodic full write if the historian's gap semantics need it.
3. Parse each source's config once, when the source list changes, not every
   cycle in three places.
4. Batch the historian write into fewer, larger transactions with prepared
   statements, if a profile shows `insert_batch` matters once 1–3 are done.

### 5.2 glibc vs musl memory

Measure the glibc build with `MALLOC_ARENA_MAX=2` and with `malloc_trim`
after the import, to confirm (or not) that arenas explain the 30–137 MiB
anonymous gap. That matters for anyone who builds Voltrus against glibc
(Debian packages, `cargo install`), not for the musl release binaries.

## 6. Threats to validity

- **Not a Raspberry Pi.** A Ryzen 5 PRO 4650U laptop, the measured process
  held to one core's worth of CPU time by a cgroup quota (spread over 12
  logical CPUs, at laptop clock speeds). Instructions per change carry over
  to other x86-64 machines better than CPU % does. On a Cortex-A72/A76 both
  will differ, and nothing here says whether 10,000 tags fit within 15 % of a
  Pi core.
- **The machine was not idle.** Other development processes (editors, dev
  servers, a browser) ran during the study. The 1-min load average reached 27
  in some runs. Round-robin ordering spreads this over all clients, and
  instructions per change hardly move with it (min–max columns). CPU % and
  the delivered share of a client pinned at the limit (asyncua at 100 ms) do
  move.
- **Two sessions.** Reps 1–2 and the first run of rep 3 ran on 2026-11-29.
  The rest of rep 3 and all 64 MiB runs ran on 2026-11-30, after the first
  session was cut short. The binaries, settings and machine were the same;
  results.jsonl has all 93 runs.
- **Unequal work.** Voltrus keeps a live cache and, with the cycle on, stores
  and evaluates every tag. The baselines decode and count. The cycle-off row
  is the like-for-like ingest figure; the cycle-on rows are what a Voltrus
  install costs.
- **One server, one subscription, Double values, security None.** Encryption,
  many servers, other data types and network latency are not covered. The
  simulator runs on the same machine.
- **Three runs per cell.** Medians of three with min–max shown; no
  confidence intervals are claimed.
- **Window edges.** Delivered % is accurate to about ±2 % (values over
  100 % are that edge effect). Section 8 replaces it, for Voltrus, with an
  exact count per simulator tick; the baseline clients still have only the
  window figure.

## 7. How to reproduce

On Linux with a systemd user session (cpu and memory controllers delegated,
as on most current distributions), Rust, `cargo-zigbuild` and zig, Python 3,
Node.js, and `kernel.perf_event_paranoid` ≤ 2:

```bash
git clone https://github.com/VoltrusID/voltrus-scada && cd voltrus-scada
DOCS=docs/benchmarks/opcua-ingest scenarios/opcua-bench/study.sh
```

`study.sh` builds both Voltrus binaries and the simulator, installs the pinned
baseline clients into `target/opcua-bench-tools` (`clients/setup.sh`: a Python
venv, a local npm directory, the Telegraf tarball checked against its SHA-256;
nothing global, no root), runs every cell, writes
`target/opcua-bench-study/{env.txt,results.jsonl,tables.md}` and the two
charts. It takes about three and a half hours. `REPEATS`, `CELLS`, `CLIENTS`,
`CPU_QUOTA` and `MEMORY_MAX` change the matrix; `BIN_MUSL_BEFORE=<dir>` adds a
musl build of another commit to the memory runs. A single run:

```bash
scenarios/opcua-bench/bench.py --bin target/release --client node-opcua --tags 10000 --rate-ms 1000 \
    --change-pct 10 --cpu-quota 100 --memory-max 512M
```

The raw results of this report are in
[`opcua-ingest/results.jsonl`](opcua-ingest/results.jsonl), one JSON line per
run.

## 8. Follow-up, 2026-11-30: the persistence cycle and the 0.2 % gap

### 8.1 Was anything lost at 100,000 changes/s?

No. `delivered %` divides the client's value counter, read from its
once-a-second log line, by the simulator's tick count, read from the
simulator's own once-a-second log line. The two lines are up to a second
apart at each window edge. At 100 ms ticks that is up to 10 ticks (100,000
changes) out of about 590, so ±1.7 % per edge. Across the 12 runs at
100 ms in `results.jsonl` the figure ranges from 99.2 % to 100.9 % for every
client. Voltrus' 99.8 % and node-opcua's 100.3 % are both inside that range:
the counter does not over-count, the window edges move.

To count exactly, Voltrus builds with `VOLTRUS_BENCH_SEQ=1` (benchmark hook,
off by default, in PR #55) note per tag the last simulator tick they saw.
`opcua-sim` writes tick n to tag k as n + k·10⁻⁶, so a value names its tick.
The hook logs, per tick, the distinct changes received from the server, those
written to the cache, repeats (same tag and tick twice) and changes older
than one already seen. `bench.py` compares each tick of the window with what
the simulator changed in it (known exactly: a window of ⌈tags × pct / 100⌉
tags moving on each tick; the last tag is not monitored). No window edges
are involved.

Result, 27 runs, three cells, three builds/variants (table below): every
tick of every run received exactly the changes the simulator made. 0
missing, 0 extra, 0 repeated, 0 reordered. That is about 5.9 million changes
per run at 10,000 tags / 100 ms (580–600 ticks of 9,999 changes). So none of the candidate causes
applies: no monitored-item queue overflow (that would show as missing
ticks), no publish requests too few, no MaxNotificationsPerPublish cap
dropping anything, no loss inside Voltrus.

What the exact count does show: at 100 ms only about 60 % of the changes
reach the live cache. The server sends the changes of two consecutive ticks
close together; Voltrus' per-tag feed keeps each tag's newest value until the
cache writer takes it, so the older one is replaced (the existing
`superseded` counter, about 40,000/s). That is the feed's design: the live
cache holds the latest value per tag, and the historian and alarms read it
every 5 s. Every change is received; not every change becomes a separate
cache write.

### 8.2 Changed-tags-only persistence cycle

PR #55 (stacked on #54) changes the 5 s cycle:

- the historian is offered only readings that are new since the previous
  cycle (value, quality or the tag's own read time changed) and every reading
  of a tag with a heartbeat (`history_max_interval_secs`). Polled tags are
  read on every poll and are stored every cycle as before. An OPC UA tag that
  reported nothing is no longer stored again with another tag's timestamp;
- each tag's `source_config` is parsed when it changes, not three times per
  cycle;
- alarm evaluation asks the database only about tags over a limit, with an
  open alarm or with a delay running;
- each historian batch is inserted in index order.

Same harness, settings and machine as sections 2–4 (1-core quota, 512 MiB,
20 s warm-up, 60 s window). Voltrus musl builds only: "PR #54" is #54's head
(83ad380) plus the benchmark hook (12fca50), "PR #55" is e401f2d. The
"cycle off" row is the #55 build with `persist_interval_secs: 86400`. Medians
of three, round-robin order. Raw data:
[`opcua-ingest/results-cycle.jsonl`](opcua-ingest/results-cycle.jsonl).

| Cell | Build | delivered % (window) | delivered, exact | reached the cache | instr/change (median) | instr/change (min–max) | CPU % of one core | latency p99 ms | RSS MiB |
|---|---|---|---|---|---|---|---|---|---|
| 10,000 tags, 1 s, 10 % | PR #54 | 98.3 | 100 % (0 missing) | 100 % | 61,350 | 61,263–61,400 | 2.4 | 912 | 36 |
| | PR #55 | 98.3 | 100 % (0 missing) | 100 % | 36,227 | 33,977–36,704 | 1.2 | 915 | 36 |
| | PR #55, cycle off | 100.0 | 100 % (0 missing) | 100 % | 4,522 | 4,517–4,522 | 0.4 | 1,004 | 34 |
| 50,000 tags, 1 s, 10 % | PR #54 | 100.0 | 100 % (0 missing) | 100 % | 61,823 | 59,117–63,447 | 14.6 | 1,002 | 85 |
| | PR #55 | 101.7 | 100 % (0 missing) | 100 % | 36,867 | 34,355–37,239 | 5.8 | 1,019 | 71 |
| | PR #55, cycle off | 100.0 | 100 % (0 missing) | 100 % | 3,969 | 3,830–3,972 | 1.3 | 1,000 | 64 |
| 10,000 tags, 100 ms, 100 % | PR #54 | 100.4 | 100 % (0 missing) | 60.6 % | 3,062 | 3,056–3,075 | 11.6 | 68 | 37 |
| | PR #55 | 99.8 | 100 % (0 missing) | 60.7 % | 3,122 | 3,107–3,127 | 11.2 | 153 | 36 |
| | PR #55, cycle off | 99.3 | 100 % (0 missing) | 58.5 % | 2,495 | 2,488–2,510 | 8.9 | 127 | 35 |

What it shows:

- **At 1 s rates the cycle costs 43 % less.** Its share (cycle on minus off)
  falls from about 57,000 to 32,000 instructions per change at 10,000 and
  50,000 tags. That is what changed-only should give here: at 10 % per second
  half the tags change within a 5 s cycle, so the historian writes half the
  rows. At 50,000 tags CPU went from 14.6 % to 5.8 % of one core.
- **The historian insert is still most of the cycle.** With the cycle on,
  Voltrus is still about 89 % cycle at 50,000 tags. A timing of the cycle's
  phases (#54 build, 50,000 tags) put 95 % of it in `insert_batch`: about
  6 µs and ~29,000 user-space instructions per SQLite row into `telemetry`
  and its `(device_id, metric, timestamp)` index. Parsing configs and alarms
  were negligible in this benchmark, because the imported OPC UA tags have no
  data sources (only the 12 default Modbus ones do): candidates 1 and 3 of
  section 5.1 matter for installations with many configured tags, not for
  this cell. Sorting the batch into index order did not change the
  instruction count measurably. In a standalone SQLite test with the same
  schema (50,000 rows per batch, 2 MiB page cache) it cut wall time per row
  from 21 to 6 µs, mostly kernel page reads, which instructions per change
  do not count.
- **No gain at 100 ms / 100 %, as expected.** Every tag changes in every
  cycle, so there is nothing to skip; 3,062 vs 3,122 instructions per change
  is within run-to-run spread plus the sort.
- **p99 latency at 100 ms is load-sensitive.** Per run it scattered between
  46 and 187 ms for both builds, following the machine's load. Nothing on the
  ingest path changed between the two builds except the counting hook, which
  both have.
- RSS is unchanged at 10,000 tags. At 50,000 tags the median end-of-window
  RSS is lower with #55 (71 vs 85 MiB): the batch holds half the rows.

Next for the cycle: the per-row cost of the `telemetry` insert itself (a
clustered `WITHOUT ROWID` table on `(device_id, metric, timestamp)` would
drop one of the two b-trees; a larger page cache costs RSS), and a heartbeat
default for flat report-by-exception tags if trends need points between
changes.

**Machine load.** These runs shared the laptop with other development work
(test suites and builds in other projects). The 1-minute load average was
4–48 during the runs, higher than in sections 2–4. Instructions per change
hardly move with load (min–max columns); CPU % and latency do.
