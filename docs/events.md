# Events (sequence of events)

History (`telemetry`, [historian.md](historian.md)) samples the live cache every few seconds for trends. Telecontrol
devices send something history cannot keep: every change, each with the device's own time stamp. A breaker that trips
and recloses within two seconds sends two events; the history sample may see neither.

The `events` table keeps every such event:

| Column | Meaning |
|---|---|
| `device_id`, `metric` | the cache device (`dnp3_1`, `iec104_3`) and the point's name |
| `source_ts_ms` | the time the device stamped the event (Unix ms); empty for data without a time tag |
| `recv_ts_ms` | the time this server received it |
| `value`, `quality` | the value and the quality summary used everywhere else |
| `quality_detail` | the protocol's own flags as bits: IV, NT, SB, BL, OV, EI (IEC 104); RESTART, COMM_LOST, LOCAL_FORCED, REMOTE_FORCED (DNP3); see `src/quality.rs` `detail` |
| `cause` | why the device sent it: the IEC 104 cause of transmission (`spont`, `inrogen`, `retrem`, ...), `event` or `integrity` for DNP3 |
| `flags` | `CLOCK_SUSPECT` (the time stamp is ahead of this server's clock), `TIME_INVALID` (the device marked it invalid), `DROPPED` (a record of events lost because the writer's queue was full), `TAKEOVER` (a redundant-pair takeover happened here) |

Drivers that record events: DNP3 (every event object, not only the last one per point) and IEC 104.

- Only the active node of a redundant pair stores events, as with history.
- The writer queues up to 50,000 events and writes them in batches. When the queue is full, the events are counted and
  one `dropped` record says how many were lost: nothing is lost silently.
- Events are kept for 365 days.
- `GET /api/v1/events?device_id=&metric=&from_ms=&to_ms=&limit=` lists them, newest first by the device's time
  (receive time when there is none). The times filter on the same.
- The live cache also carries `quality_detail` per metric (non-zero only), next to `quality`.
