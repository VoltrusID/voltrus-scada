# Benchmarks

Every number names where its clock starts and where it stops. Numbers with different start and end
points measure different things and are not compared with each other. All runs are lab runs on one
laptop unless the report says otherwise: read them for the shape of the result, then measure on your
own hardware with the published harness.

| Report | Starts | Ends | Products | Date |
|---|---|---|---|---|
| [Machine change to painted frame](e2e-latency.md) | a Modbus register changes on the device | the new value is painted in a headless Chromium (next animation frame) | Voltrus SCADA 0.84.0, Node-RED + Dashboard 2.0, FUXA, Ignition | 2026-12-31 (earlier: 2026-12-11) |
| [Footprint](../footprint.md) | — | idle RAM, CPU, disk and start time of the same small project | Voltrus SCADA and three other SCADA products | 2026-11-24/25 |
| [Footprint, same harness as the latency report](e2e-latency.md#footprint-session-of-2026-12-31) | — | CPU and memory while polling 100 tags, idle and with one browser; disk; start time | Voltrus SCADA 0.84.0, Node-RED + Dashboard 2.0, FUXA, Ignition | 2026-12-31 (earlier: 2026-12-11) |
| [OPC UA ingest](opcua-ingest.md) | the simulator's send time of a value | the value in Voltrus' live cache (no browser, no screen) | Voltrus and three open-source OPC UA clients | 2026-11-29/30 |
| [Upgrade and failover availability](upgrade-availability.md) | a request to the operator address | its answer (outage = time without answers) | Voltrus SCADA single node and Enterprise pair | 2026-12-07/08 |
| [Hot standby takeover](https://github.com/VoltrusID/voltrus-scada-enterprise/blob/master/docs/enterprise/hot-standby.md#check-it-works) | `kill -9` of the active node | the standby reports itself active | Voltrus SCADA Enterprise pair | 2026-11-16 |

## Durability

Voltrus SCADA measured against itself, before and after a change: what survives a fault and what
the change costs the live path. These reports compare Voltrus releases, not products; the rules
below for product comparisons do not apply to them.

| Report | What is done to the server | What is counted | Versions | Date |
|---|---|---|---|---|
| [Lose nothing](lose-nothing.md) | `kill -9` three times, the database file locked, the MQTT broker cut | values, alarms and MQTT messages kept against what the simulated machine served; screen latency before and after | v0.59.0 and v0.60.0 | 2026-12-12 |
| [Driver isolation](driver-isolation.md) | the Modbus driver process killed (`kill -9`) and hung (SIGSTOP) | time until values come back; screen latency in-process and isolated | v0.61.0 | 2026-12-12 |

## Storage

Where Voltrus keeps its history: its own SQLite historian against external stores it could write to.
Storage engines, not SCADA products.

| Report | What is written | What is measured | Stores | Date |
|---|---|---|---|---|
| [History stores](historian-sinks.md) | 24 h of 1,000 tags at 1 s; then 10,000 tags/s live | load rate and CPU per sample, bytes per sample after compression, six trend queries, live write latency and server CPU | Voltrus SQLite historian, TimescaleDB 2.32, QuestDB 10.3 | 2026-12-12 |

## Rules for these reports

- **Same method for every product compared.** Same harness, same machine, same simulator, same
  poll rate and tag count, runs interleaved so every product meets the same background load.
- **Only products whose licence allows publishing results.** Open-source products are run from
  their official packages or images. Commercial products whose terms treat benchmark results as
  confidential are not published.
- **No estimates.** A product that could not be set up and run properly is left out, not guessed.
- **Raw results next to the report**, one JSON file per run, with the harness, versions, config and
  host recorded inside.
