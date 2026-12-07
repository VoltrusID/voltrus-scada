# OPC UA client benchmark

The OPC UA client benchmark now lives in its own repository,
**[opcua-bench](https://github.com/dzulfikar08/opcua-bench)** (MIT OR
Apache-2.0): the simulator, a standalone client built from the Voltrus
ingest path in `src/opcua.rs`, and baseline clients (gopcua, Telegraf,
open62541, Eclipse Milo, asyncua, node-opcua), measured the same way under a
1-core and memory limit. New results are published there.

The scripts in this directory stay because they measure the whole Voltrus
server rather than one client: they import the devices through the API and
count everything the server does per value (historian, alarms and flows
included). [docs/footprint.md](../../docs/footprint.md#opc-ua-client) and
[docs/benchmarks/opcua-ingest.md](../../docs/benchmarks/opcua-ingest.md)
were measured with them.

```bash
VOLTRUS_SKIP_UI_EMBED=1 cargo build --release --features alloc-count --bin voltrus --bin opcua-sim
scenarios/opcua-bench/bench.py --bin target/release --tags 10000 --rate-ms 1000 --change-pct 10 --out results.jsonl
scenarios/opcua-bench/table.py results.jsonl
scenarios/opcua-bench/study.sh      # the study of docs/benchmarks/opcua-ingest.md
```

Each script explains its options in its header (`bench.py --help`). Needs
Linux, Python 3 and `kernel.perf_event_paranoid` at 2 or lower.
