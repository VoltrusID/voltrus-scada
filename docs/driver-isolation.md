# Driver isolation

A driver that crashes the process (an abort, a stack overflow, running out of
memory) or hangs a runtime thread would take the whole server down with it:
live screens, history, alarms, every other device. With driver isolation the
devices of a protocol are polled by a child process that the server supervises
and restarts, the way a process monitor watches the driver processes of a
classic SCADA system.

Driver isolation is **opt-in**: it is off unless `driver_isolation.protocols`
lists a protocol. It becomes a default for new installs only after a longer
soak test with real devices.

```yaml
driver_isolation:
  protocols: [modbus, opcua, s7, ethernet_ip, dnp3, iec104, bacnet, voltrus_plc]   # default: none (all drivers in the server process)
  # executable: /opt/voltrus/voltrus   # default: this server's own executable
```

## How it works

- One child per isolated protocol: `voltrus driver-host <protocol>`, the same
  executable. It runs the same poller as the server would, against a cache of
  its own.
- The server sends the child `start` and `stop` lines (JSON) on its stdin. The
  child sends every device snapshot back as a JSON line on its stdout, a line
  when a device stops answering or answers again, plus a heartbeat every
  second. Its log goes to the server's log (stderr).
- The server puts each snapshot in its cache. From there everything is as
  before: live screens, history, alarms, scripts, MQTT.
- **A device stops answering:** it goes offline as it would with the driver in
  the server (bad quality, `device_disconnected` event), also when it is off
  from the start. Up to v0.75.0 the server was not told: the device stayed
  online with its last values.
- **The child exits, crashes or is killed:** its devices go offline at once
  (bad quality, `device_disconnected` event). It is started again after 0.5 s,
  then 1, 2, 4 … up to 30 s if it keeps dying (back to 0.5 s after a minute of
  good running), with the same devices.
- **The child hangs:** it is killed and restarted when it sends nothing, not
  even its heartbeat, for 10 s.
- The child exits when the server closes its input, so it never outlives the
  server. On Linux the server's systemd unit also holds it.
- `GET /api/v1/health/ready` lists the processes and the restarts since start:
  `"driver_processes": {"running": [{"protocol": "modbus", "pid": 4242}], "restarts": 0}`.

## What is isolated, what is not (0.66)

| | Isolated | In the server |
|---|---|---|
| Modbus TCP polling | yes, when listed | simulated devices, devices bound to a network interface (`network:`) |
| OPC UA polling (subscriptions and reads) | yes, when listed | |
| S7 polling | yes, when listed (since 0.62) | |
| EtherNet/IP polling | yes, when listed (since 0.62) | |
| DNP3 (polling, events, controls, integrity poll) | yes, when listed (since 0.64) | |
| IEC 104 (data, events, commands) | yes, when listed (since 0.64) | |
| BACnet/IP (polling, COV, writes) | yes, when listed (since 0.65) | |
| Voltrus PLC (polling, the device write API) | yes, when listed (since 0.66) | |
| MQTT (the embedded broker) | | all: it is a server, not a device driver (its port, client sessions and retained messages live in the server) |
| Writes to devices (command queue) of an isolated protocol | yes, since 0.63: they run in the same driver process as its polling | |
| MQTT command writes (published to the embedded broker) and internal tags (stored in the database) | | all: no device driver behind them |
| Per-device traffic view | not recorded for isolated devices | |

A panic inside one device's poller (not a crash of the process) stops only
that device's task, isolated or not; isolation is about faults that take the
process down or stall it.

## Telecontrol (DNP3, IEC 104)

- Sequence-of-events records the drivers make go to the server's event store,
  in batches, as when they run in-process.
- The node's role in a redundant pair is passed to the driver process at its
  start and within 100 ms of every change. An IEC 104 driver on a passive node
  holds a stopped connection (STOPDT) and starts data transfer when its node
  becomes active. Controls are refused on a passive node, in the server before
  they reach the driver.
- The DNP3 integrity poll of the API (`POST /api/v1/dnp3/devices/{id}/integrity`)
  runs on the driver process's session.

## Writes

Since 0.63 a write (command queue, faceplates, scripts, the tag API) to a device
of an isolated protocol is carried out by that protocol's driver process:

- The server sends the write with everything the driver needs (device, register
  or tag, value) and waits for the answer. Write policy, audit trail, read-back
  and the command queue's 30 s write timeout stay in the server.
- A driver process that dies with a write in flight fails that write at once.
  One that hangs fails it when the server kills it (10 s without a heartbeat).
  The server keeps running meanwhile.
- OPC UA writes use the driver process's own session. Before 0.63, a write to an
  isolated OPC UA device failed with "device not connected", because the server
  had no session of its own.

## Cost

Measured with the screen latency benchmark: see
[benchmarks/driver-isolation.md](benchmarks/driver-isolation.md).
