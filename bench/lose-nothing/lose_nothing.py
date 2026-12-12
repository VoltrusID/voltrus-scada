#!/usr/bin/env python3
"""Lose-nothing test: kill -9 the server, lock its database and cut the MQTT broker
mid-run, then count what reached the database and the broker against what the
simulated machine served.

One process runs the machine (a Modbus TCP server), the broker (a minimal MQTT
3.1.1 broker that records every PUBLISH and acknowledges it) and the schedule;
Voltrus SCADA runs as a child process. See README.md.

  python3 lose_nothing.py --bin <voltrus binary> --dir <empty work dir> [--mqtt]

Registers (holding, unit 1):
  0 "counter": counts up by one every COUNTER_S seconds.
  1 "wave":    100 for WAVE_HIGH_S seconds out of every WAVE_PERIOD_S, else 0;
               the tag has a warning limit of 50, so each high phase is one alarm.
"""
import argparse
import asyncio
import json
import os
import signal
import sqlite3
import struct
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path

COUNTER_S = 2.0
WAVE_PERIOD_S = 9.0
WAVE_HIGH_S = 3.0
MODBUS_PORT = 5521
MQTT_PORT = 18831
HTTP_PORT = 3221


class Machine:
    """Modbus TCP server; logs every read of registers 0-1 with the values it served."""

    def __init__(self):
        self.t0 = time.time()
        self.reads = []  # (t, counter, wave_index or None)

    def counter(self, t):
        return int((t - self.t0) / COUNTER_S) + 1

    def wave(self, t):
        k, r = divmod(t - self.t0, WAVE_PERIOD_S)
        return (100, int(k)) if r < WAVE_HIGH_S else (0, None)

    async def handle(self, reader, writer):
        try:
            while True:
                head = await reader.readexactly(7)
                tid, pid, length, unit = struct.unpack(">HHHB", head)
                pdu = await reader.readexactly(length - 1)
                fc = pdu[0]
                if fc in (3, 4):
                    addr, qty = struct.unpack(">HH", pdu[1:5])
                    t = time.time()
                    regs = [0] * qty
                    c = self.counter(t)
                    w, k = self.wave(t)
                    for i in range(qty):
                        a = addr + i
                        regs[i] = c & 0xFFFF if a == 0 else (w if a == 1 else 0)
                    if addr <= 1 < addr + qty or addr == 0:
                        self.reads.append((t, c, k))
                    body = bytes([fc, qty * 2]) + b"".join(struct.pack(">H", r) for r in regs)
                else:
                    body = bytes([fc | 0x80, 1])
                writer.write(struct.pack(">HHHB", tid, pid, len(body) + 1, unit) + body)
                await writer.drain()
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        finally:
            writer.close()


class Broker:
    """Minimal MQTT 3.1.1 broker: CONNECT, PUBLISH QoS 0/1, PINGREQ, DISCONNECT."""

    def __init__(self):
        self.got = []  # (t, topic, payload)
        self.server = None
        self.writers = set()

    async def start(self):
        self.server = await asyncio.start_server(self.handle, "127.0.0.1", MQTT_PORT)

    async def stop(self):
        self.server.close()
        for w in list(self.writers):
            w.transport.abort()
        await self.server.wait_closed()
        self.server = None

    async def handle(self, reader, writer):
        self.writers.add(writer)
        try:
            while True:
                kind = (await reader.readexactly(1))[0]
                mult, length = 1, 0
                while True:
                    b = (await reader.readexactly(1))[0]
                    length += (b & 0x7F) * mult
                    mult *= 128
                    if not b & 0x80:
                        break
                body = await reader.readexactly(length)
                t = kind & 0xF0
                if t == 0x10:
                    writer.write(b"\x20\x02\x00\x00")
                elif t == 0x30:
                    qos = (kind >> 1) & 3
                    tl = struct.unpack(">H", body[:2])[0]
                    topic = body[2 : 2 + tl].decode()
                    at = 2 + tl
                    if qos:
                        pkid = body[at : at + 2]
                        at += 2
                    self.got.append((time.time(), topic, body[at:].decode()))
                    if qos:
                        writer.write(b"\x40\x02" + pkid)
                elif t == 0xC0:
                    writer.write(b"\xd0\x00")
                elif t == 0xE0:
                    break
                await writer.drain()
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        finally:
            self.writers.discard(writer)
            writer.close()


class DbLock:
    """Hold a write lock on the database file, the outage a SQLite historian sees
    when a backup tool or another process holds the file."""

    def __init__(self, path):
        self.path = path
        self.release = threading.Event()
        self.held = threading.Event()

    def __enter__(self):
        def hold():
            c = sqlite3.connect(self.path, timeout=30, isolation_level=None)
            c.execute("BEGIN EXCLUSIVE")
            self.held.set()
            self.release.wait()
            c.execute("ROLLBACK")
            c.close()

        self.thread = threading.Thread(target=hold, daemon=True)
        self.thread.start()
        self.held.wait(30)
        return self

    def __exit__(self, *a):
        self.release.set()
        self.thread.join()


def write_config(work, mqtt, persist_s):
    regs = "\n".join(
        f'      - name: "{n}"\n        address: {a}\n        type: "uint16"'
        for n, a in (("counter", 0), ("wave", 1))
    )
    pub = (
        f"""mqtt_publisher:
  host: 127.0.0.1
  port: {MQTT_PORT}
  client_id: lose-nothing
  topic_prefix: plant
  include: ["**"]
  qos: 1
"""
        if mqtt
        else ""
    )
    (work / "voltrus.yaml").write_text(
        f"""server_port: {HTTP_PORT}
server_host: "127.0.0.1"
db_path: "test.db"
cookie_secure: false
persist_interval_secs: {persist_s}
{pub}devices:
  - id: "machine"
    ip: "127.0.0.1"
    port: {MODBUS_PORT}
    unit_id: 1
    interval_ms: 50
    endianness: "big"
    registers:
{regs}
"""
    )


class Server:
    def __init__(self, binary, work):
        self.binary, self.work = binary, work
        self.proc = None
        self.log = open(work / "voltrus.log", "ab")
        self.up = []  # (start, end) of each run

    def start(self):
        self.proc = subprocess.Popen(
            [self.binary, "voltrus.yaml"],
            cwd=self.work,
            stdout=self.log,
            stderr=subprocess.STDOUT,
            env={**os.environ, "RUST_LOG": "info"},
        )
        self.up.append([time.time(), None])

    def kill9(self):
        self.proc.send_signal(signal.SIGKILL)
        self.proc.wait()
        self.up[-1][1] = time.time()

    def stop(self):
        self.proc.send_signal(signal.SIGTERM)
        try:
            self.proc.wait(30)
        except subprocess.TimeoutExpired:
            self.kill9()
            return
        self.up[-1][1] = time.time()


async def wait_ready(timeout=60):
    end = time.time() + timeout
    while time.time() < end:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{HTTP_PORT}/api/v1/health/ready", timeout=1):
                return
        except Exception:
            await asyncio.sleep(0.2)
    raise SystemExit("server not ready")


def prepare_tags(work):
    """Give the wave tag a warning limit of 50 (and no critical limit)."""
    db = sqlite3.connect(work / "test.db", timeout=30)
    rows = db.execute("SELECT id, key, device_id FROM data_sources").fetchall()
    keys = {k: i for i, k, d in rows}
    wave = [i for i, k, d in rows if k.endswith("wave")]
    db.execute("UPDATE data_sources SET warn_val = 50, crit_val = 1000 WHERE id = ?", (wave[0],))
    db.commit()
    db.close()
    return keys


async def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--dir", required=True)
    ap.add_argument("--mqtt", action="store_true", help="the build has the MQTT publisher")
    ap.add_argument("--persist-s", type=int, default=1)
    ap.add_argument("--label", default="")
    ap.add_argument("--out")
    a = ap.parse_args()
    work = Path(a.dir)
    work.mkdir(parents=True, exist_ok=True)
    if any(work.iterdir()):
        raise SystemExit(f"{work} is not empty")
    write_config(work, a.mqtt, a.persist_s)

    machine = Machine()
    msrv = await asyncio.start_server(machine.handle, "127.0.0.1", MODBUS_PORT)
    broker = Broker()
    await broker.start()
    server = Server(a.bin, work)
    events = []

    def note(what):
        events.append((round(time.time() - machine.t0, 1), what))
        print(f"[{events[-1][0]:6.1f}s] {what}", flush=True)

    # First start creates the database and the tags; set the alarm limit, restart.
    server.start()
    await wait_ready()
    await asyncio.sleep(2)
    server.stop()
    keys = prepare_tags(work)
    machine.reads.clear()
    machine.t0 = time.time()
    broker.got.clear()
    server.up.clear()

    sleep = asyncio.sleep
    server.start()
    note("start")
    await wait_ready()
    await sleep(15)
    note("database locked")
    with DbLock(str(work / "test.db")):
        await sleep(10)
        note("kill -9 while the database is locked")
        server.kill9()
        await sleep(2)
        server.start()
        note("restart")
        await sleep(13)
    note("database unlocked")
    await sleep(15)
    note("broker cut")
    await broker.stop()
    await sleep(10)
    note("kill -9 while the broker is down")
    server.kill9()
    await sleep(2)
    server.start()
    note("restart")
    await sleep(10)
    await broker.start()
    note("broker back")
    await sleep(15)
    note("kill -9 in normal operation")
    server.kill9()
    await sleep(2)
    server.start()
    note("restart")
    await sleep(20)
    note("stop (SIGTERM)")
    server.stop()
    msrv.close()
    await broker.stop()

    # ── Count ──
    reads = machine.reads
    counter_read = sorted({c for _, c, _ in reads})
    waves_read = sorted({k for _, _, k in reads if k is not None})
    db = sqlite3.connect(work / "test.db")
    ckey = [k for k in keys if k.endswith("counter")][0]
    wkey = [k for k in keys if k.endswith("wave")][0]
    hist = db.execute(
        "SELECT DISTINCT value FROM telemetry WHERE metric LIKE '%counter'"
    ).fetchall()
    hist = sorted(int(v) for (v,) in hist)
    hist_rows = db.execute("SELECT COUNT(*) FROM telemetry WHERE metric LIKE '%counter'").fetchone()[0]
    alarms = db.execute(
        "SELECT triggered_at FROM alarms WHERE source_key = ? ORDER BY triggered_at", (wkey,)
    ).fetchall()
    alarm_waves = sorted(
        {int((t - machine.t0 + 1) // WAVE_PERIOD_S) for (t,) in alarms}
    )
    db.close()

    def missing(want, have):
        return sorted(set(want) - set(have))

    def when(counter_value):
        return round((counter_value - 1) * COUNTER_S, 1)

    result = {
        "label": a.label,
        "binary": a.bin,
        "persist_interval_s": a.persist_s,
        "events": events,
        "server_runs": [[round(s - machine.t0, 1), round(e - machine.t0, 1)] for s, e in server.up],
        "historian": {
            "counter_values_read": len(counter_read),
            "counter_values_stored": len(set(hist) & set(counter_read)),
            "rows": hist_rows,
            "missing": [[v, when(v)] for v in missing(counter_read, hist)],
        },
        "alarms": {
            "high_phases_read": len(waves_read),
            "alarms_stored": len(alarms),
            "high_phases_with_alarm": len(set(alarm_waves) & set(waves_read)),
            "missing_phases": [[k, round(k * WAVE_PERIOD_S, 1)] for k in missing(waves_read, alarm_waves)],
        },
    }
    if a.mqtt:
        topic = [t for _, t, _ in broker.got if t.endswith("counter")]
        got = []
        for _, t, p in broker.got:
            if t.endswith("counter"):
                v = json.loads(p).get("v")
                if v is not None:
                    got.append(int(v))
        order_ok = all(x <= y for x, y in zip(got, got[1:])) or None
        # Out of order only where a resend repeats a value already delivered.
        firsts = []
        for v in got:
            if v not in firsts:
                firsts.append(v)
        result["mqtt"] = {
            "counter_values_read": len(counter_read),
            "counter_values_received": len(set(got) & set(counter_read)),
            "messages": len(topic),
            "duplicates": len(got) - len(set(got)),
            "first_arrivals_in_order": firsts == sorted(firsts),
            "missing": [[v, when(v)] for v in missing(counter_read, got)],
        }
    print(json.dumps(result, indent=2))
    if a.out:
        Path(a.out).write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    asyncio.run(main())
