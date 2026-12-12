# History stores: the Voltrus SQLite historian, TimescaleDB and QuestDB

Measured 2026-12-12 on one laptop, single runs of each load, and three live runs per store. Harness
and method: [scenarios/historian-sinks](../../scenarios/historian-sinks/README.md). Raw results:
[historian-sinks/results.jsonl](historian-sinks/results.jsonl).

## Question

Voltrus keeps its history in SQLite ([historian.md](../historian.md)), and an external history
store is on the plan. This report answers two questions:
- Would TimescaleDB or QuestDB be a better place for that history, and what would each cost?
- How does the built-in historian compare with them?

## Setup

| | |
|---|---|
| Machine | AMD Ryzen 5 PRO 4650U (12 logical CPUs), 31 GiB, Linux 7.2.11. Other Docker stacks were running at the same time. |
| Voltrus | Library at 76ceeaa (v0.61.0). Its own `insert_batch`, `pack_history`, `query_history` and `query_device_series`, run in the harness process. |
| TimescaleDB | 2.32.2 on PostgreSQL 17.12, official image, automatic tuning for 4 GiB (`shared_buffers` 1 GB). Hypertable with 1-hour chunks, index on `(tag, ts desc)`, compression segmented by tag. Loaded with binary COPY. |
| QuestDB | 10.3.0 (OSS), official image. WAL table partitioned by hour, `tag` as a symbol. Loaded with the official Rust client (ILP over HTTP). |
| Limits | Each database server: 2 CPUs, 4 GiB. One client connection. |
| Data | 1,000 tags every second for 24 h: 86.4 M samples. The tag mix is the one from [historian.md](../historian.md#size). No deadband. |

## Results

### Loading 24 hours (86.4 M samples, batches of 60,000)

| | Voltrus SQLite | TimescaleDB | QuestDB |
|---|---:|---:|---:|
| Samples/s | 293,000 | 147,000 | 261,000 |
| CPU per sample, writing (client + server) | 3.4 µs | 6.3 µs | 7.0 µs |
| Compression after each hour | 134 s in total, 1.3 µs CPU per sample | 71 s, 0.8 µs | none in OSS |
| CPU per sample, all in | 4.7 µs | 7.2 µs | 7.0 µs |

- TimescaleDB's server used about 0.9 of a core: one COPY connection runs on one backend process.
- QuestDB's server used both of its CPUs.
- QuestDB rows were queryable 0.18 s after the last batch was accepted.

### Size after compression

| | Voltrus SQLite | TimescaleDB | QuestDB |
|---|---:|---:|---:|
| Bytes per sample | **2.54** | 2.77 | 20.3 |
| 24 h of 1,000 tags at 1 s | 219 MB | 240 MB | 1,753 MB |

- TimescaleDB's figure includes its indexes. Its compression took the chunks from 9.98 GB to
  240 MB (42×).
- QuestDB OSS stores columns uncompressed: 8 bytes for the timestamp, 8 for the value and 4 for
  the symbol key.
- With an index on the tag symbol (below), QuestDB used about 29 bytes per sample. That
  measurement came after the live runs had added samples, so it is approximate.

### Queries (median of 7, warm)

| Query | Voltrus SQLite | TimescaleDB | QuestDB | QuestDB, tag indexed |
|---|---:|---:|---:|---:|
| One tag, raw, newest hour (3,600 rows) | 220 ms | **9.6 ms** | 77 ms | 13.7 ms |
| One tag, raw, an hour from a day ago | 255 ms | **4.2 ms** | 42 ms | 16.1 ms |
| One tag, min/avg/max per minute, 24 h | 36 ms | **26 ms** | 132 ms | 102 ms |
| 50 tags, min/avg/max per 5 min, 24 h | **259 ms** | 456 ms | 1,436 ms | 1,232 ms |
| Latest value of all 1,000 tags | not stored (in-memory cache) | 8.6 ms | **7.7 ms** | not comparable¹ |
| Two tags aligned by time, 1 h (as-of join) | no such query | 628 ms | 175 ms | **19.8 ms** |

¹ Run after the live test had added 10,000 more tags.

- The first QuestDB run had no index on the tag symbol, the schema its documentation shows for
  ILP. TimescaleDB had its `(tag, ts)` index from the start. The indexed column is the fairer
  comparison for per-tag queries.
- TimescaleDB's as-of join is a `LATERAL` subquery. QuestDB has `ASOF JOIN` built in.
- In the QuestDB columns, the 50-tag trend times varied from 0.6 to 1.9 s between runs.

### Live: 10,000 tags written every second, 180 s, 3 runs

| | Voltrus SQLite | TimescaleDB | QuestDB |
|---|---:|---:|---:|
| Write accepted, p50 | 177–307 ms | 65–116 ms | **28–73 ms** |
| Write accepted, p99 | 311–621 ms | 214–533 ms | **58–296 ms** |
| Queryable, p50 / p99 | as accepted | as accepted | 38–88 / 70–477 ms |
| Writes over 1 s | 1 of 540 | 0 | 0 |
| Server CPU, share of one core | n/a (in-process) | **6.9–9.4 %** | 29–55 % |
| Harness process CPU | 15–24 % | 0.4–0.6 % | 0.3–0.5 % |
| Server memory peak (cgroup, page cache included) | n/a | 3.4 GB | 2.2 GB |

- QuestDB accepts a write once it is in its WAL; it becomes queryable after the WAL is applied.
  "Queryable" was probed on every 10th write.
- For Voltrus SQLite, the harness process is the store: every insert runs in it. The live test
  wrote into the raw table without packing, which in production runs every 10 minutes.
- A single SQLite file taking 10,000 tags/s is not how Voltrus is deployed. One server at the
  edge polls its own tags. The row is here to show where that limit is.

## Findings

1. **The built-in historian stores as compactly as TimescaleDB, and its raw reads have a bug.**
   - At 2.54 bytes per sample, the packed blocks are slightly smaller than TimescaleDB's
     compressed chunks (2.77).
   - Writing and packing cost the least CPU of the three.
   - Reading one tag's raw hour takes 220–255 ms, against 4–10 ms on TimescaleDB.
   - The cause is `count_samples` in `src/storage/historian.rs`. Its filter
     `(?1 IS NULL OR device_id = ?1)` stops SQLite from using the
     `(device_id, metric, timestamp)` index for a prepared statement. `EXPLAIN QUERY PLAN` shows
     `SCAN telemetry USING COVERING INDEX` instead of `SEARCH`, so every raw trend reads the whole
     hour of every tag.
   - Fixed in #105, after this run; see [After the fix](#after-the-fix).
2. **As an external store, TimescaleDB fits Voltrus better than QuestDB OSS.** TimescaleDB:
   - took 7 to 8 times less disk;
   - used 4 to 6 times less server CPU than QuestDB at the live rate (run by run);
   - was fastest on raw and one-tag trend queries;
   - is PostgreSQL, so it brings SQL joins to the rest of the data and streaming replication.
3. **QuestDB was ahead in three places:**
   - load rate on one connection (1.8× TimescaleDB);
   - write latency;
   - aligning tags by time (`ASOF JOIN`: 20 ms against 628 ms).

   It was behind on disk (no compression in OSS) and on the 50-tag trend (1.2–1.4 s). It also
   spent much more server CPU on small, frequent writes.

## After the fix

Fixed in #105, which chooses the device and tag conditions per call. Measured on 2026-12-12: the
same 24 h data set loaded again with the fixed library, then the old and the new build run
alternately against that one database file, twice each. Medians of 7. The laptop was busy (load
average about 27 on 12 threads), which is why the old build's figures are higher than in the
Queries table above.

| Query | Before #105 | After #105 |
|---|---:|---:|
| One tag, raw, newest hour | 319–579 ms | 1.8–4.5 ms |
| One tag, raw, an hour from a day ago | 767–843 ms | 0.7–1.3 ms |

The trend-bucket queries (`query_device_series`) don't use the changed code. Both builds measured
them at the same speed, within the noise. TimescaleDB and QuestDB were not run again: their
figures in the Queries table come from the first run.

## Limits

- One laptop with other work running. The loads ran once each; the live test ran three times, and
  its ranges are wide.
- Default server settings apart from the 2-CPU/4-GiB limit and TimescaleDB's automatic tuning. A
  tuned QuestDB, for example a different commit or WAL setting, or TimescaleDB with parallel COPY,
  could change the load and CPU rows.
- QuestDB features this run didn't use: Enterprise (replication, compression) and the conversion of
  partitions to Parquet.
- Every sample stored, no deadband. A deadband reduces every store's data, by a factor that
  depends on the plant ([historian.md](../historian.md#size)).
