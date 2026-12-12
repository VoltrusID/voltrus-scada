# MQTT publisher (unified namespace)

Voltrus SCADA can publish tag values to an external MQTT broker, one topic per
tag, so other systems (a cloud dashboard, a data platform, another site) read
the plant's values from a unified namespace. It is separate from the embedded
broker (`mqtt_broker:`), which takes values and commands *in*.

```yaml
mqtt_publisher:
  host: broker.example.com
  port: 8883                # default 1883, or 8883 with tls
  tls: true
  ca_file: /etc/voltrus/broker-ca.pem   # optional; public web roots are trusted without it
  client_id: voltrus-line1  # default voltrus-<host name>
  username: voltrus         # password here, or VOLTRUS_MQTT_PUBLISHER_PASSWORD
  topic_prefix: plant1      # default voltrus
  include: ["**"]           # globs on the tag key or path (** any, * any but /)
  exclude: []
  qos: 1                    # 0 or 1
  retain: true
  heartbeat_secs: 0         # >0: every tag again this often, changed or not
  deadband: 0               # smaller value changes are not published
  spool: true               # keep the queue on disk across restarts
  spool_max_messages: 100000
```

The settings are read at start. The tag list is read again every 10 s, so tags
added, renamed or moved are picked up without a restart.

## Topics and payload

- Topic: `<topic_prefix>/<path>` for a tag with a path (the tag tree, the UNS
  path), `<topic_prefix>/<key>` for one without.
- Payload: JSON `{"v": 21.5, "q": "good", "s": "normal", "ts": 1765500000123}`:
  value (`null` when it could not be read), data quality, status (`normal`,
  `warning`, `critical`, `offline`) and read time in Unix ms. The same object
  scripts and custom pages get from the tag API.
- Report by exception: a tag is published when its value, quality or status
  changes (past `deadband`), and once at start. Retained by default, so a new
  subscriber sees every tag's last value at once.

## Store-and-forward

Every message is appended to a spool next to the database
(`<db_path>.mqtt.spool`) before it is sent. While the broker is unreachable
(down, network cut, wrong password) messages wait there and are sent in order,
oldest first, as soon as the connection is back, also after Voltrus itself was
restarted or killed. With QoS 1 a message leaves the spool only after the
broker acknowledged it: delivery is at least once, so a message the broker
received just before a cut may arrive twice. QoS 0 sends without waiting
(nothing is kept once written to the socket).

When more than `spool_max_messages` wait, the oldest are dropped and counted.
The position of the last delivered message is saved in `<db_path>.mqtt.ack`
once a second.

`GET /api/v1/health/ready` shows the publisher's state:
`"mqtt_publisher": {"connected": true, "published": 1234, "queued": 0, "dropped": 0}`.

## Beside the live path

The publisher reads the tag snapshot the live data path already builds for the
tag API (scripts, custom pages), after the web clients got their update. It
never sits between a device and the screen: a slow or absent broker does not
delay the live view. Measured in
[benchmarks/lose-nothing.md](benchmarks/lose-nothing.md).

## Redundant pairs

Only the active node produces messages. Each node has its own spool; a standby
that takes over starts publishing from the values it then reads. Give both
nodes the same `client_id` only if the broker should drop the old node's
session when the new one connects.

## Not yet

- Sparkplug B payloads (NBIRTH/DBIRTH from equipment types).
- Settings in the web client; today `config.yaml` only.
- Client certificates (mutual TLS) for the broker connection.
