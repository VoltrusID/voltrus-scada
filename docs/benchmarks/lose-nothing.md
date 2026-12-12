# Lose nothing: crashes, a locked database and a broker cut (v0.60.0)

A durability report: Voltrus SCADA before and after a change, not a product comparison.

Measured on 2026-12-12 on one laptop (AMD Ryzen 5 PRO 4650U, 31 GiB RAM, Arch Linux, kernel
7.2.11). Harness and method: [`bench/lose-nothing`](../../bench/lose-nothing/README.md). Raw results:
[`lose-nothing/2026-12-12/`](lose-nothing/2026-12-12/).

## What was done to the server

One run lasts 114 s. A simulated machine counts up every 2 s (register `counter`) and raises a
condition for 3 s out of every 9 s (register `wave`, warning limit 50). Voltrus polls it every 50 ms
with `persist_interval_secs: 1` and publishes both tags to an MQTT broker (QoS 1). On a fixed
schedule the harness:

1. locks the database file for 25 s (another process holds a write transaction, what a backup tool
   or a second process does to a SQLite file), and `kill -9`s the server 10 s into the lock;
2. cuts the MQTT broker for 22 s, and `kill -9`s the server 10 s into the cut;
3. `kill -9`s the server once more in normal operation;

then counts which counter values Voltrus read (the machine logs every read) against what is in the
database and what the broker received, and which high phases it read against the alarms stored.

## Results

| | v0.59.0 | v0.60.0 run 1 | v0.60.0 run 2 |
|---|---|---|---|
| Counter values read by Voltrus | 51 | 51 | 51 |
| … in the historian | 45 | 50 | 50 |
| … missing | 6: the 5 read while the database was locked before the `kill -9` (16–25 s), and 1 read in the last 0.2 s before a `kill -9` | 1: read in the 0.2 s before a `kill -9`, after the last persistence pass | same as run 1 |
| High phases read | 11 | 11 | 11 |
| … with an alarm stored | 10 (the one during the lock is gone) | 11 | 11 |
| … received by the broker | (no publisher) | 51 of 51, first arrivals in order, 1 duplicate | 51 of 51, in order, 1 duplicate |

- v0.59.0 is the GitHub release binary; v0.60.0 is a release build of this branch. The v0.59.0 run
  wrote its files to tmpfs, the v0.60.0 runs to the SSD; a `kill -9` keeps the page cache either way.
- The one value v0.60.0 loses is the pass it was killed in: it was read 0.2 s before the `kill -9`
  and the next persistence pass (1 s interval) never came. That is the design bound: at most one
  `persist_interval_secs` of readings.
- The duplicate is QoS 1 at-least-once: the delivered position is saved once a second, so a
  `kill -9` sends again what the broker acknowledged in the last second.
- A server started while its database is locked waits for the lock before it polls (13 s here):
  the restart's own writes need the file. Nothing is read in that time, so nothing is counted.
- Alarms raised while the database was locked were stored when it came back, with the time their
  condition was seen; one was raised during the lock, spooled, survived the `kill -9` and was stored
  at the restart.

## The live path did not get slower

The [screen latency benchmark](e2e-latency.md) (100 tags, 50 ms poll, Grid view, 100 changes per
run, 3 interleaved runs per build), three builds side by side from the same toolchain (glibc
release builds): `base` = v0.59.0, `new` = this branch, `new+mqtt` = this branch publishing all 100
tags to a local broker (about 100 messages/s while the device runs).

Session 1 (files on tmpfs, load average 1.6–4.2):

| Build | Machine → painted p50 / p95 / p99 ms | First read → painted p50 / p95 / p99 | CPU % of one core |
|---|---|---|---|
| base (v0.59.0) | 31 / 57 / 67 | 4 / 18 / 25 | 1.57–1.66 |
| new | 33 / 57 / 63 | 4 / 18 / 26 | 1.63–1.73 |
| new + MQTT | 34 / 59 / 67 | 4 / 19 / 26 | 2.16–2.27 |

Session 2 (files on the SSD, final build). Rounds 2 and 3 ran while other work loaded the laptop
(load average up to 27), so their tails are wide; round 1 (load 2.5–4.7) is the clean one:

| Build | Round 1: machine → painted p50 / p95 / p99 | Round 1: first read → painted | All 3 rounds pooled: machine → painted | Pooled: first read → painted |
|---|---|---|---|---|
| base (v0.59.0) | 33 / 55 / 74 | 4 / 17 / 24 | 36 / 62 / 82 | 7 / 27 / 43 |
| new | 33 / 60 / 68 | 4 / 21 / 39 | 37 / 63 / 81 | 7 / 28 / 58 |
| new + MQTT | 36 / 55 / 74 | 4 / 18 / 32 | 34 / 56 / 69 | 4 / 19 / 32 |

Raw files: [`e2e-latency/2026-12-12-v0.60.0/`](e2e-latency/2026-12-12-v0.60.0/) (session 2; the
session 1 files were replaced by it). The product's own path (first read → painted) has a p50 of 4 ms
in every build; the differences between builds are inside the spread between runs of one build. The
spool, the durable alarm commits and the publisher are not on that path: the persistence pass and the
publisher run beside it.

## Cost

Disk writes and CPU over 180 s windows, the latency setup's device serving (100 tags, background
changes once a second, `persist_interval_secs: 5`, files on the SSD), two rounds
([`disk-cpu.jsonl`](lose-nothing/2026-12-12/disk-cpu.jsonl)):

| Build | Disk writes KiB/s (round 1, 2) | CPU % of one core |
|---|---|---|
| base (v0.59.0) | 21.7, 38.4 | 0.99, 0.97 |
| new | 42.1, 63.4 | 0.98, 1.04 |
| new + MQTT (100 tags) | 48.4, 72.2 | 1.54, 1.55 |

- The spool costs about 20–25 KiB/s of disk writes at this rate: one append and one `fdatasync` per
  persistence pass. The numbers grow from round 1 to round 2 for every build (the database grows), so
  compare within a round. `historian_spool_sync: false` drops the sync for SD cards and slow flash;
  a crash of the process then still loses nothing, a power cut can.
- CPU: no difference measurable for the spool; the publisher adds about 0.5 % of one core at about
  100 messages/s.
- An idle spool is a few hundred bytes: it is emptied once it passes 256 KiB with nothing waiting.
