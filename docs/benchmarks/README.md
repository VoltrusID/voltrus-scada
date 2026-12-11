# Benchmarks

Every number names where its clock starts and where it stops. Numbers with different start and end
points measure different things and are not compared with each other. All runs are lab runs on one
laptop unless the report says otherwise: read them for the shape of the result, then measure on your
own hardware with the published harness.

| Report | Starts | Ends | Products | Date |
|---|---|---|---|---|
| [Machine change to painted frame](e2e-latency.md) | a Modbus register changes on the device | the new value is painted in a headless Chromium (next animation frame) | Voltrus SCADA, Node-RED + Dashboard 2.0, FUXA, Ignition | 2026-12-11 |
| [Footprint](../footprint.md) | — | idle RAM, CPU, disk and start time of the same small project | Voltrus SCADA and three other SCADA products | 2026-11-24/25 |
| [Footprint, same harness as the latency report](e2e-latency.md#footprint) | — | CPU and memory while polling 100 tags, idle and with one browser; disk; start time | Voltrus SCADA, Node-RED + Dashboard 2.0, FUXA, Ignition | 2026-12-11 |
| [OPC UA ingest](opcua-ingest.md) | the simulator's send time of a value | the value in Voltrus' live cache (no browser, no screen) | Voltrus and three open-source OPC UA clients | 2026-11-29/30 |
| [Upgrade and failover availability](upgrade-availability.md) | a request to the operator address | its answer (outage = time without answers) | Voltrus SCADA single node and Enterprise pair | 2026-12-07/08 |
| [Hot standby takeover](https://github.com/VoltrusID/voltrus-scada-enterprise/blob/master/docs/enterprise/hot-standby.md#check-it-works) | `kill -9` of the active node | the standby reports itself active | Voltrus SCADA Enterprise pair | 2026-11-16 |

## Rules for these reports

- **Same method for every product compared.** Same harness, same machine, same simulator, same
  poll rate and tag count, runs interleaved so every product meets the same background load.
- **Only products whose licence allows publishing results.** Open-source products are run from
  their official packages or images. Commercial products whose terms treat benchmark results as
  confidential are not published.
- **No estimates.** A product that could not be set up and run properly is left out, not guessed.
- **Raw results next to the report**, one JSON file per run, with the harness, versions, config and
  host recorded inside.
