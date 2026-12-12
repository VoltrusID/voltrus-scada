# Driver isolation

A driver that crashes the process (an abort, a stack overflow, running out of
memory) or hangs a runtime thread would take the whole server down with it:
live screens, history, alarms, every other device. With driver isolation the
devices of a protocol are polled by a child process that the server supervises
and restarts, the way a process monitor watches the driver processes of a
classic SCADA system.

```yaml
driver_isolation:
  protocols: [modbus, opcua, s7, ethernet_ip]   # default: none (all drivers in the server process)
  # executable: /opt/voltrus/voltrus   # default: this server's own executable
```

## How it works

- One child per isolated protocol: `voltrus driver-host <protocol>`, the same
  executable. It runs the same poller as the server would, against a cache of
  its own.
- The server sends the child `start` and `stop` lines (JSON) on its stdin. The
  child sends every device snapshot back as a JSON line on its stdout, plus a
  heartbeat every second. Its log goes to the server's log (stderr).
- The server puts each snapshot in its cache. From there everything is as
  before: live screens, history, alarms, scripts, MQTT.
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

## What is isolated, what is not (0.62)

| | Isolated | In the server |
|---|---|---|
| Modbus TCP polling | yes, when listed | simulated devices, devices bound to a network interface (`network:`) |
| OPC UA polling (subscriptions and reads) | yes, when listed | |
| S7 polling | yes, when listed (since 0.62) | |
| EtherNet/IP polling | yes, when listed (since 0.62) | |
| DNP3, IEC 104, BACnet, Voltrus PLC, MQTT | | all |
| Writes to devices (command queue) | | all protocols |
| Per-device traffic view | not recorded for isolated devices | |

A panic inside one device's poller (not a crash of the process) stops only
that device's task, isolated or not; isolation is about faults that take the
process down or stall it.

## Cost

Measured with the screen latency benchmark: see
[benchmarks/driver-isolation.md](benchmarks/driver-isolation.md).
