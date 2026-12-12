# Driver isolation: what the child process costs the live path (v0.61.0)

Measured on 2026-12-12 on one laptop (AMD Ryzen 5 PRO 4650U, 31 GiB RAM, Arch Linux, kernel
7.2.11), with the [screen latency benchmark](e2e-latency.md) harness and setup: 100 uint16 tags
polled every 50 ms, Grid view, 100 changes per run, 3 interleaved runs per configuration. One release
build of this branch (glibc), run twice side by side as systemd user services, files on the SSD:

- `inproc`: Modbus polled in the server process (as before, the default);
- `iso`: `driver_isolation: {protocols: [modbus]}`, Modbus polled by a `voltrus driver-host` child.
  The child runs in the same service cgroup, so its CPU and memory are counted.

| Configuration | Machine → painted p50 / p95 / p99 ms | First read → painted p50 / p95 / p99 | CPU % of one core | Memory MiB |
|---|---|---|---|---|
| inproc | 30 / 56 / 65 | 4 / 17 / 25 | 1.59–1.68 | 76.5–95.4 |
| iso | 32 / 58 / 70 | 4 / 19 / 30 | 2.11–2.21 | 80.2–80.8 |

Per run ([raw files](e2e-latency/2026-12-12-v0.61.0/)); load average 3.7–13 during the session:

| Run | Machine → painted p50 / p95 / p99 | First read → painted |
|---|---|---|
| inproc r1 | 30 / 51 / 61 | 4 / 17 / 24 |
| iso r1 | 33 / 56 / 70 | 4 / 18 / 24 |
| inproc r2 | 33 / 63 / 76 | 4 / 22 / 28 |
| iso r2 | 31 / 58 / 79 | 4 / 18 / 31 |
| inproc r3 | 30 / 54 / 60 | 4 / 15 / 23 |
| iso r3 | 31 / 62 / 70 | 5 / 28 / 33 |

- The product's path stays at a p50 of 4 ms; the tails are a few ms longer with the child (pooled p95
  19 against 17 ms, p99 30 against 25 ms). The extra hop is one JSON line per device update over a pipe
  (about 3 KB for 100 tags) and a snapshot swap in the server's cache.
- CPU: about +0.5 % of one core at 100 tags and 20 updates per second, the encoding and decoding of
  those lines.
- Memory: the child adds a process; the totals overlap with the in-process runs.

## Faults

[`tests/driver_isolation.rs`](../../tests/driver_isolation.rs) runs the real `voltrus` binary as the
child against a Modbus device in the test:

| Fault | What happened |
|---|---|
| `kill -9` of the driver process | the device went offline at once; values again 507 ms later (restart after 0.5 s); the server never stopped |
| SIGSTOP of the driver process (hung) | killed after the 10 s hang timeout and restarted; values again 12.0 s after the stop |
| The device stopped by the server | stops in the child; no late value brings it back |

## v0.63.0: writes in the driver process

Both builds had Modbus isolated. Before = v0.62.0 (writes in the server), after = the v0.63.0
branch (writes in the driver process). Both are local glibc release builds, run side by side; same
harness and setup as above, 3 interleaved runs each, load average 2.5–16.5
([raw files](e2e-latency/2026-12-12-v0.63.0/)).

| Build | Machine → painted p50 / p95 / p99 ms | First read → painted p50 / p95 / p99 | CPU % of one core |
|---|---|---|---|
| v0.62.0 | 32 / 57 / 66 | 4 / 17 / 28 | 2.04–2.17 |
| v0.63.0 | 31 / 58 / 69 | 5 / 18 / 29 | 2.10–2.29 |

The live path is the same code in both, and the numbers agree within the spread between runs.

[`tests/driver_isolation_writes.rs`](../../tests/driver_isolation_writes.rs), release test build:

| Measurement | Result |
|---|---|
| Write round trip to a test device on this host, median of 20 | 91 µs in the server process, 221 µs through the driver process |
| Write while the driver process hangs (SIGSTOP) | Fails after 10.9 s (hang timeout, then the kill); the server's 10 ms ticker was at most 1 ms late meanwhile |
| After the restart | The next write succeeds |

## v0.64.0: IEC 104 and DNP3

[`tests/driver_isolation_iec104_latency.rs`](../../tests/driver_isolation_iec104_latency.rs),
release test build: a spontaneous change of a float on an in-process IEC 104 outstation, timed until
the server's cache shows it, 50 changes each.

| Driver | Median |
|---|---|
| In the server process | 1268 µs |
| In a driver process | 1409 µs |

[`tests/driver_isolation_telecontrol.rs`](../../tests/driver_isolation_telecontrol.rs): after a
`kill -9` of the IEC 104 driver and of the DNP3 driver, values were back 508 ms after the device
went offline, for each.

## v0.65.0: BACnet/IP

[`tests/driver_isolation_bacnet_latency.rs`](../../tests/driver_isolation_bacnet_latency.rs),
release test build, against `bacnet-sim`: a present-value change (WriteProperty from the test),
timed until the server's cache shows it, polling every 50 ms, 40 changes each.

| Driver | Median |
|---|---|
| In the server process | 51.36 ms |
| In a driver process | 51.52 ms |

The median is about one poll interval in both cases: the poll dominates and the driver process adds
about 0.2 ms. [`tests/driver_isolation_bacnet.rs`](../../tests/driver_isolation_bacnet.rs): `kill -9`
of the BACnet driver, values again 509 ms after the device went offline.

## v0.66.0: Voltrus PLC

[`tests/driver_isolation_voltrus_plc_latency.rs`](../../tests/driver_isolation_voltrus_plc_latency.rs),
release test build, against a fake PLC runtime (HTTP): a variable change, timed until the server's
cache shows it, polling every 50 ms, 40 changes each. In the server process: 51.49 ms. In a driver
process: 51.42 ms. The poll interval dominates; the two are within noise.
