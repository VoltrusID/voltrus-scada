# Voltrus PLC devices

Voltrus SCADA reads PLCs that run the Voltrus PLC runtime. There is no screen
for them yet: devices and tags are added through the API
(`/api/v1/voltrus-plc/devices`, admin only) or a
[project file](project-format.md) (`voltrus_plc_devices`).

| `transport` | Runtime | `url` | Read | Write |
|---|---|---|---|---|
| `grpc` (default) | Linux (`voltrus-runtime`: RevPi, Raspberry Pi, industrial PC) | `host` or `host:port`, port 50051 when left out | yes | yes |
| `websocket` | ESP32, over its HTTP API | `host` or `host:port`, port 80 when left out | yes | yes |

```bash
URL=http://localhost:3000; KEY=<admin API key>
curl -s -X POST -H "X-API-Key: $KEY" -H 'content-type: application/json' \
  -d '{"name":"Mixer","url":"10.0.0.5"}' "$URL/api/v1/voltrus-plc/devices"
curl -s -X POST -H "X-API-Key: $KEY" -H 'content-type: application/json' \
  -d '{"variable_name":"speed","display_name":"Motor speed"}' \
  "$URL/api/v1/voltrus-plc/devices/1/tags"
curl -s -X POST -H "X-API-Key: $KEY" "$URL/api/v1/voltrus-plc/devices/1/start"
```

## Reading over gRPC

* The runtime pushes the variables every `interval_ms` while its program runs.
  When the program is stopped it sends nothing: after three intervals (at
  least 2 s) the tags read OFFLINE, and the server's log says why.
* BOOL reads as 0 or 1. Text, and the arrays and structures the runtime sends
  as text, have no number, so a tag on one stays OFFLINE.
* A forced variable reads as good: it is the value the program works with.
* The connection has no TLS and no login, because the runtime has none. Keep
  the PLC on a network only the control system reaches.
* Runtimes released so far keep one push interval for all their watchers, so
  the PLC editor's live view follows the SCADA's `interval_ms`, or the other
  way round, whichever connected last.

## Writing

A tag that is set writable is written like any other: from a screen, a flow, a
recipe or the commands API, with its limits, reason and rate checks.
`POST /api/v1/voltrus-plc/devices/{id}/write` writes a variable at once.

A write sets the variable once, in its own type; the PLC program can change it
on the next scan. The runtime refuses a value the variable cannot take (a
fraction for an INT, 2 for a BOOL) and any write to a forced variable, and the
command fails with that reason. This needs a runtime with `WriteVariable`
(voltrus-explorers #197):

* An older **Linux** runtime is not written; the command says to update it.
* Older **ESP32** firmware cannot be told apart. It *forces* the variable, so
  the PLC program cannot change it until the force is removed, and it drops
  the decimals (10.7 becomes 10). Update the firmware before you make a tag of
  an ESP32 writable.

This is not the Voltrus Gateway, which has a gRPC service of its own for other
protocols.
