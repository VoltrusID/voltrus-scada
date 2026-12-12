# History stores: the Voltrus SQLite historian, TimescaleDB and QuestDB

The harness behind [docs/benchmarks/historian-sinks.md](../../docs/benchmarks/historian-sinks.md).
It asks whether an external history store is worth adding to Voltrus, and which one. It writes
the same synthetic plant data to three stores and measures:
- load rate;
- CPU per sample;
- size after compression;
- trend queries;
- a live load.

The three stores:
- **sqlite**: Voltrus' own historian, through the library's real `insert_batch`,
  `pack_history`, `query_history` and `query_device_series`, as the server calls them.
- **timescale**: TimescaleDB, set up as follows:
  - one hypertable `samples (ts timestamptz, tag int, value float8)` with 1-hour chunks;
  - an index on `(tag, ts desc)`;
  - compression segmented by tag and ordered by time;
  - data loaded with binary `COPY`.
- **questdb**: QuestDB, set up as follows:
  - one WAL table `samples (ts timestamp, tag symbol, value double)`, partitioned by hour;
  - data loaded with the official Rust client (`questdb-rs`, ILP over HTTP).

Both database servers run in Docker, limited to 2 CPUs and 4 GiB each. The harness is a single
client with a single connection.

## Run

```bash
./run.sh                                  # 24 h of 1,000 tags, live test 3 x 180 s at 10,000 tags/s
HOURS=2 REPS=1 LIVE_SECS=10 ./run.sh      # a quick check
```

Needs Docker, `jq` and a Rust toolchain. The crate is standalone: it is not a member of the Voltrus
workspace, so its database clients never reach the product's dependencies. It builds the Voltrus
library with `VOLTRUS_SKIP_UI_EMBED=1`, because the web client is not needed. Results go to
`docs/benchmarks/historian-sinks/results.jsonl`, one JSON line per measurement, with a `host` line
that records the machine, the versions and the image digests.

Disk: about 3 GB while it runs. Afterwards, remove everything with:

```bash
docker rm -f hs-timescale hs-questdb && rm -rf /tmp/hs-bench
```

## Phases

| Phase | What happens | Clock |
|---|---|---|
| `load` | Every sample of each hour is generated first, then written in batches of 60 s (60,000 samples). After each hour, the store compresses the hours before it: Voltrus packs, TimescaleDB runs `compress_chunk`, and QuestDB OSS has no compression. | From the first batch sent to the last one accepted. For QuestDB, it also includes the wait until every row can be queried (`visible_wait_s`). CPU is this process plus the server container's cgroup. |
| `query` | Six queries, each run once to warm up and then 7 times; the median is reported. | From the query sent to the last row received. Same client and text protocol for both servers (`simple_query` over the PostgreSQL wire protocol). |
| `size` | Compresses everything, the newest hour included, then measures. | Voltrus: used database pages, minus an empty database's schema. TimescaleDB: `hypertable_size`, indexes included. QuestDB: the table directory, after its applied WAL is purged. |
| `live` | 10,000 tags written once a second as one batch, for 180 s. | Write latency: from the batch sent to the batch accepted. For QuestDB, every 10th second also measures how long until that second can be queried (`visible_*`). Server CPU is shown as a share of one core. |

The report also has a run of the QuestDB queries with an index on the tag symbol. It was made by
hand after `run.sh`, with `alter table samples alter column tag add index` and then
`historian-sinks query questdb --hours 24`. That run came after the live test, so its
latest-value query and its size include the live samples; they are marked as such in the results.

## The data

The signal mix and the seed are copied from `src/storage/tests/historian_bench.rs`, the benchmark
behind the size figures in [docs/historian.md](../../docs/historian.md). The mix:
- 450 slow process values;
- 150 setpoints;
- 200 digitals;
- 50 counters;
- 50 totalisers;
- 100 noisy signals.

Every tag is stored every second, with no deadband. A deadband would shrink every store's data;
how much depends on the plant, not on the store.

## Durability settings, as shipped

The three stores don't promise the same thing when a write is accepted:

| Store | When a write is accepted |
|---|---|
| Voltrus SQLite | Committed in WAL mode, `synchronous=NORMAL`: no fsync per commit. |
| TimescaleDB | Committed with `synchronous_commit=on`: one fsync per commit. |
| QuestDB | In the WAL with the default `cairo.commit.mode=nosync`, then applied to the table in the background. |

With one commit per 60,000 samples when loading, and one per second in the live test, these
settings are a small part of the measured cost.
