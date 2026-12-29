#!/usr/bin/env python3
"""Compare voltrus-plant-sim (Rust) with plant-sim.py byte for byte.

Both run deterministically: no noise (gauss -> mean, uniform -> middle, randint -> 0x1234), the wall clock fixed at
an epoch, the WTP clock at step * 0.5 s. After N steps, every model value is compared (equal to 1e-12, for libm differences in the last bit), then both serve on their own
ports without ticking and receive the same battery of Modbus, S7comm and EtherNet/IP requests (valid, invalid and
writes followed by reads); every response must be identical.

    python3.11 tests/compare.py path/to/voltrus-plant-sim

Use Python 3.11 (the version on the demo host): 3.12's sum() of floats is compensated, the port mirrors 3.11.
"""
import asyncio
import importlib.util
import math
import os
import random
import socket
import struct
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
SCENARIO = os.path.abspath(os.path.join(HERE, '..', '..'))
sys.path.insert(0, SCENARIO)
DT = 0.5

random.gauss = lambda mu, sigma: mu
random.uniform = lambda a, b: a + (b - a) * 0.5
random.randint = lambda a, b: 0x1234
_real_monotonic = time.monotonic


def load_python(epoch, steps):
    time.time = lambda: epoch
    spec = importlib.util.spec_from_file_location('plant_sim', os.path.join(SCENARIO, 'plant-sim.py'))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    clock = [0.0]
    time.monotonic = lambda: clock[0]
    plant = mod.Plant()
    for k in range(1, steps + 1):
        clock[0] = k * DT
        plant.step()
    time.monotonic = _real_monotonic
    return mod, plant


def py_values(plant):
    out = {}
    for d in (plant.v, plant.vert.v, plant.line.v):
        out.update(d)
    return out


def rs_values(binary, epoch, steps):
    txt = subprocess.run([binary, '--test-steps', str(steps), '--test-epoch', repr(epoch), '--dump'],
                         check=True, capture_output=True, text=True).stdout
    out = {}
    for ln in txt.splitlines():
        k, v = ln.split(' ', 1)
        out[k] = float(v)
    return out


def compare_values(py, rs):
    bad = []
    if set(py) != set(rs):
        bad.append(f'keys differ: only python {sorted(set(py) - set(rs))}, only rust {sorted(set(rs) - set(py))}')
    for k in sorted(set(py) & set(rs)):
        a, b = float(py[k]), rs[k]
        # libm differences (glibc vs musl hypot/tan) can move the last bit; anything above 1e-12 is a real difference
        if not (a == b or (math.isnan(a) and math.isnan(b)) or abs(a - b) <= 1e-12 * max(abs(a), abs(b))):
            bad.append(f'{k}: python {a!r} rust {b!r}')
    return bad


# ── request battery ──

def mb(tid, unit, pdu):
    return struct.pack('>HHHB', tid, 0, len(pdu) + 1, unit) + pdu


def modbus_requests():
    reqs = []
    tid = 1
    def add(unit, pdu):
        nonlocal tid
        reqs.append(mb(tid, unit, pdu))
        tid += 1
    for fc in (3, 4):
        add(1, struct.pack('>BHH', fc, 0, 94))
    for base, words in ((0, 94), (1000, 82 * 2), (2000, 47 * 2), (3000, 51 * 2), (4000, 43 * 2)):
        a = 0
        while a < words:
            q = min(125, words - a)
            add(1, struct.pack('>BHH', 3, base + a, q))
            a += q
        add(1, struct.pack('>BHH', 3, base + 1, 3))          # odd start
        add(1, struct.pack('>BHH', 3, base + words - 2, 4))  # runs past the block
    for unit, lo, hi in ((100, 817, 844), (227, 3, 64), (225, 259, 304)):
        add(unit, struct.pack('>BHH', 3, lo, hi - lo + 1))
        add(unit, struct.pack('>BHH', 3, lo, 1))
        add(unit, struct.pack('>BHH', 3, 0, 2))
        add(unit, struct.pack('>BHH', 3, 5000, 4))
    add(1, struct.pack('>BHH', 3, 5000, 15))
    add(7, struct.pack('>BHH', 3, 5005, 2))
    add(1, struct.pack('>BHH', 3, 5000, 20))
    add(1, struct.pack('>BHH', 3, 0, 0))
    add(1, struct.pack('>BHH', 3, 0, 126))
    add(1, struct.pack('>BHH', 3, 9000, 2))
    add(1, struct.pack('>BHH', 2, 0, 8))   # unsupported function
    # writes: run commands, setpoint (clamped), read-only tag, out of range, odd address, then read back after a step
    add(1, struct.pack('>BHH', 6, 2 * 2, 0))       # p101a_run off
    add(1, struct.pack('>BHH', 6, 200, 1))        # beyond TAGS
    add(1, struct.pack('>BHH', 6, 0, 5))          # intake_flow: not writable
    add(1, struct.pack('>BHHB', 16, 46 * 2, 2, 4) + struct.pack('>f', 9.0))     # cl2_dose_sp -> clamped 5
    add(1, struct.pack('>BHHB', 16, 27 * 2, 2, 4) + struct.pack('>f', 63.5))    # fcv201_pos manual
    add(1, struct.pack('>BHHB', 16, 1, 2, 4) + struct.pack('>f', 1.0))          # odd address
    add(1, struct.pack('>BHHB', 16, 0, 1, 2) + b'\0\0')                         # qty 1
    add(1, struct.pack('>BHHB', 16, 46 * 2, 2, 4) + struct.pack('>f', float('nan')))  # NaN setpoint ignored
    add(1, struct.pack('>BHH', 3, 0, 94))
    return reqs


def s7_requests():
    cr = bytes([3, 0, 0, 22, 17, 0xE0, 0, 0, 0, 1, 0, 0xC1, 2, 1, 0, 0xC2, 2, 1, 2, 0xC0, 1, 0x0A])
    def job(ref, params):
        s7 = struct.pack('>BBHHHH', 0x32, 1, 0, ref, len(params), 0) + params
        return struct.pack('>BBH', 3, 0, 7 + len(s7)) + b'\x02\xf0\x80' + s7
    setup = job(1, bytes([0xF0, 0, 0, 1, 0, 1, 0x01, 0xE0]))
    def item(ts, num, db, area, byte, bit=0):
        return bytes([0x12, 0x0A, 0x10, ts]) + struct.pack('>HHB', num, db, area) + (byte * 8 + bit).to_bytes(3, 'big')
    reads = []
    ref = 2
    for db, end in ((1, 120), (20, 140)):
        for off in range(0, end, 2):
            reads.append(job(ref, bytes([0x04, 1]) + item(0x02, 4, db, 0x84, off))); ref += 1
    reads.append(job(ref, bytes([0x04, 5]) + item(0x01, 1, 1, 0x84, 0) + item(0x01, 1, 1, 0x84, 1) + item(0x04, 1, 1, 0x84, 2)
                     + item(0x08, 1, 1, 0x84, 4) + item(0x06, 1, 1, 0x84, 8))); ref += 1
    reads.append(job(ref, bytes([0x04, 3]) + item(0x02, 1, 1, 0x84, 0) + item(0x02, 300, 1, 0x84, 0) + item(0x02, 2, 9, 0x84, 0))); ref += 1
    reads.append(job(ref, bytes([0x04, 2]) + item(0x02, 2, 1, 0x83, 0) + item(0x02, 4, 20, 0x84, 100))); ref += 1
    reads.append(job(ref, bytes([0x05, 0]))); ref += 1   # write var: not supported
    return cr, [setup] + reads


def enip_requests():
    def encap(cmd, body, ctx=b'ctx12345'):
        return struct.pack('<HHII', cmd, len(body), 0, 0) + ctx + b'\0\0\0\0' + body
    reg = encap(0x65, struct.pack('<HH', 1, 0))
    def read(name):
        n = name.encode()
        path = bytes([0x91, len(n)]) + n + (b'\0' if len(n) % 2 else b'')
        cip = bytes([0x4C, len(path) // 2]) + path + struct.pack('<H', 1)
        body = struct.pack('<IHH', 0, 0, 2) + struct.pack('<HH', 0, 0) + struct.pack('<HH', 0xB2, len(cip)) + cip
        return encap(0x6F, body)
    names = ['Capper_' + s for s in ('Running', 'Fault', 'StopCode', 'Speed_bpm', 'CycleTime_ms', 'GoodCount',
                                     'RejectCount', 'OEE', 'Availability', 'Performance', 'Quality', 'Downtime_min',
                                     'CapTorque_Ncm', 'Nope')]
    reqs = [reg] + [read(n) for n in names]
    other = struct.pack('<IHH', 0, 0, 2) + struct.pack('<HH', 0, 0) + struct.pack('<HH', 0xB2, 2) + bytes([0x0E, 0])
    reqs.append(encap(0x6F, other))
    reqs.append(encap(0x04, b''))   # ListServices: empty reply
    return reqs


def recv_reply(sock, kind):
    sock.settimeout(3)
    def exact(n):
        buf = b''
        while len(buf) < n:
            chunk = sock.recv(n - len(buf))
            if not chunk:
                return buf + b'<EOF>'
            buf += chunk
        return buf
    if kind == 'modbus':
        h = exact(7)
        return h + exact(struct.unpack('>H', h[4:6])[0] - 1) if len(h) == 7 else h
    if kind == 's7':
        h = exact(4)
        return h + exact(struct.unpack('>H', h[2:4])[0] - 4) if len(h) == 4 else h
    h = exact(24)
    return h + exact(struct.unpack('<H', h[2:4])[0]) if len(h) == 24 else h


def run_battery(ports):
    out = []
    with socket.create_connection(('127.0.0.1', ports[0])) as s:
        for r in modbus_requests():
            s.sendall(r)
            out.append(('modbus', r, recv_reply(s, 'modbus')))
    for p in ports[1:3]:
        cr, reqs = s7_requests()
        with socket.create_connection(('127.0.0.1', p)) as s:
            s.sendall(cr)
            out.append(('s7cc', cr, recv_reply(s, 's7')))
            for r in reqs:
                s.sendall(r)
                out.append(('s7', r, recv_reply(s, 's7')))
    with socket.create_connection(('127.0.0.1', ports[3])) as s:
        for r in enip_requests():
            s.sendall(r)
            out.append(('enip', r, recv_reply(s, 'enip')))
    # malformed: each must close the connection on both
    for port, junk in ((ports[0], struct.pack('>HHHB', 1, 0, 3, 1) + b'\x03\x00'), (ports[0], struct.pack('>HHHB', 1, 0, 1, 1)),
                       (ports[1], bytes([3, 0, 0, 7, 2, 0xD0, 0])), (ports[3], struct.pack('<HHII', 0x6F, 2, 0, 0) + b'x' * 12 + b'ab')):
        with socket.create_connection(('127.0.0.1', port)) as s:
            s.sendall(junk)
            s.settimeout(3)
            try:
                got = s.recv(100)
            except socket.timeout:
                got = b'<open>'
            out.append(('junk', junk, got))
    return out


def serve_python(mod, plant, ports):
    import line as packaging

    async def main():
        srv = await asyncio.start_server(lambda r, w: mod.serve(plant, r, w), '127.0.0.1', ports[0])
        await asyncio.gather(srv.serve_forever(), packaging.serve_plcs(plant.line, '127.0.0.1', *ports[1:]))
    asyncio.run(main())


def free_ports(n):
    socks = [socket.socket() for _ in range(n)]
    for s in socks:
        s.bind(('127.0.0.1', 0))
    ports = [s.getsockname()[1] for s in socks]
    for s in socks:
        s.close()
    return ports


def wait_port(p):
    for _ in range(100):
        try:
            socket.create_connection(('127.0.0.1', p), timeout=0.2).close()
            return
        except OSError:
            time.sleep(0.05)
    raise SystemExit(f'port {p} never opened')


def main():
    binary = os.path.abspath(sys.argv[1])
    if sys.version_info[:2] != (3, 11):
        print(f'warning: Python {sys.version.split()[0]}; use 3.11 for exact float sums', file=sys.stderr)
    failures = 0
    # (epoch, steps): WIB 03:00 night / 13:59 near a shift change / 10:30 day, short and long runs
    cases = [(1798491600.0, 1), (1798491600.0, 400), (1798531140.0, 900), (1798515000.0, 3000), (1798515000.0, 7200)]
    for epoch, steps in cases:
        mod, plant = load_python(epoch, steps)
        bad = compare_values(py_values(plant), rs_values(binary, epoch, steps))
        print(f'values  epoch={epoch:.0f} steps={steps}: {"OK" if not bad else f"{len(bad)} differ"}')
        for b in bad[:15]:
            print('   ', b)
        failures += bool(bad)

        if steps in (400, 7200):
            pp, rp = free_ports(4), free_ports(4)
            import threading
            threading.Thread(target=serve_python, args=(mod, plant, pp), daemon=True).start()
            rs = subprocess.Popen([binary, '--test-steps', str(steps), '--test-epoch', repr(epoch), '--port', str(rp[0]),
                                   '--s7-filler', str(rp[1]), '--s7-packer', str(rp[2]), '--enip', str(rp[3])],
                                  stdout=subprocess.DEVNULL)
            try:
                for p in pp + rp:
                    wait_port(p)
                a, b = run_battery(pp), run_battery(rp)
            finally:
                rs.kill()
            diffs = [(x, y) for x, y in zip(a, b) if x[2] != y[2]]
            print(f'protocol epoch={epoch:.0f} steps={steps}: {len(a)} exchanges, {"OK" if not diffs else f"{len(diffs)} differ"}')
            for x, y in diffs[:10]:
                print(f'    {x[0]} req {x[1].hex()}\n      python {x[2].hex()}\n      rust   {y[2].hex()}')
            failures += bool(diffs)
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
