# Lose nothing: crashes, database and broker outages

[`lose_nothing.py`](lose_nothing.py) runs a Voltrus SCADA build against a simulated machine and an
MQTT broker, kills and cuts things on a fixed schedule, then counts what reached the database and
the broker against what the machine served. Results: [docs/benchmarks/lose-nothing.md](../../docs/benchmarks/lose-nothing.md).

One Python process (3.11+, standard library only) runs:

- **the machine**: a Modbus TCP server (port 5521). Register 0 `counter` counts up by one every
  2 s; register 1 `wave` is 100 for 3 s out of every 9 s, else 0. It logs every read with the values
  it served, so the test knows exactly which counter values and which high phases Voltrus saw.
- **the broker**: a minimal MQTT 3.1.1 broker (port 18831) that records every PUBLISH and
  acknowledges it (QoS 1).
- **the schedule** (seconds from the start):

  | t | What |
  |---|---|
  | 15 | lock the database file (another process holds `BEGIN EXCLUSIVE`) |
  | 25 | `kill -9` while it is locked; restart at 27 (the restart waits for the lock) |
  | 40 | unlock |
  | 55 | cut the broker (close it and every connection) |
  | 65 | `kill -9` while the broker is down; restart at 67 |
  | 77 | broker back |
  | 92 | `kill -9` in normal operation; restart at 94 |
  | 114 | stop (SIGTERM) |

Voltrus runs as a child process: one device polled every 50 ms, `persist_interval_secs: 1`, the
`wave` tag with a warning limit of 50, and (`--mqtt`) the MQTT publisher with QoS 1.

```bash
python3 lose_nothing.py --bin <voltrus binary> --dir /tmp/ln-run --mqtt --out result.json
```

It counts:

- **historian**: the counter values Voltrus read vs the counter values in `telemetry`;
- **alarms**: the high phases Voltrus read vs the `wave` alarms in `alarms`, matched by trigger time;
- **MQTT** (`--mqtt`): the counter values Voltrus read vs those the broker received, duplicates, and
  whether first arrivals were in order.

A value read only in the moments before a `kill -9`, after the last persistence pass, is the one
loss the design allows (at most one pass).

## Latency with the changes in place

[`latency-setup.sh`](latency-setup.sh) starts a build as a systemd user service configured like
the published e2e latency setup (100 uint16 tags polled every 50 ms), optionally with the MQTT
publisher of all 100 tags pointed at [`broker.py`](broker.py). [`run-latency.sh`](run-latency.sh)
runs three such builds (`base`, `new`, `newmqtt`) through
[`bench/e2e-latency`](../e2e-latency/README.md), three interleaved rounds of 100 changes each.

```bash
python3 broker.py 18840 &
./latency-setup.sh base    <v0.59.0 binary> 3200 5502
./latency-setup.sh new     <new binary>     3201 5512
./latency-setup.sh newmqtt <new binary>     3202 5513 18840
OUT=<results folder> ./run-latency.sh
systemctl --user stop ln-base ln-new ln-newmqtt
```
