#!/usr/bin/env python3
"""Subscribed-script benchmark (docs/scripting.md#measured): what tags.subscribe costs per change.

    bench.py --bin target/release [--tags 10000] [--scripts 100] [--rate-ms 1000] [--change-pct 10]
             [--warmup 20] [--window 60] [--out results.jsonl]

Starts `opcua-sim --tags N`, a Voltrus server on a fresh database, N OPC UA tags, and measures two windows:
  A. no scripts: the server's CPU time (utime + stime from /proc) over --window seconds;
  B. --scripts service scripts, each subscribed to its own N/scripts tags with a callback that does a
     little arithmetic, plus one script subscribed to send_time that logs Date.now() minus the
     simulator's send time.
Cost per change = (CPU B - CPU A) / callbacks run in B. Latency: per dispatch, snapshot built to
callbacks done (GET /api/v1/scripts/services), and simulator send to callback (the send_time log)
next to simulator send to cache (VOLTRUS_BENCH_LATENCY_TAG). Only the processes it started are
stopped, by process group.
"""
import argparse
import http.cookiejar
import json
import os
import re
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

TICK = os.sysconf('SC_CLK_TCK')


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


class Api:
    def __init__(self, base):
        self.base = base
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def call(self, method, path, body=None, raw=None, ctype='application/json'):
        data = raw.encode() if raw is not None else (None if body is None else json.dumps(body).encode())
        for attempt in range(60):
            req = urllib.request.Request(self.base + path, method=method, data=data, headers={'Content-Type': ctype})
            try:
                with self.op.open(req, timeout=600) as r:
                    out = r.read()
                return json.loads(out) if out else None
            except urllib.error.HTTPError as e:
                if e.code != 429 or attempt == 59:  # the API's rate limit: wait and go on
                    raise
                time.sleep(1)


def wait_for(path, regex, timeout):
    end = time.time() + timeout
    while time.time() < end:
        with open(path, errors='replace') as f:
            m = re.search(regex, f.read())
        if m:
            return m
        time.sleep(0.1)
    raise RuntimeError(f'timed out waiting for {regex!r} in {path}')


def cpu_secs(pid):
    with open(f'/proc/{pid}/stat') as f:
        parts = f.read().rsplit(')', 1)[1].split()
    return (int(parts[11]) + int(parts[12])) / TICK


def pct(xs, p):
    xs = sorted(xs)
    return round(xs[min(len(xs) - 1, int(p / 100 * len(xs)))], 2) if xs else None


def log_values(path, start, end, regex):
    with open(path, errors='replace') as f:
        f.seek(start)
        return [float(x) for x in re.findall(regex, f.read(end - start))]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--bin', required=True)
    ap.add_argument('--tags', type=int, default=10000)
    ap.add_argument('--scripts', type=int, default=100)
    ap.add_argument('--rate-ms', type=int, default=1000)
    ap.add_argument('--change-pct', type=float, default=10)
    ap.add_argument('--warmup', type=int, default=20)
    ap.add_argument('--window', type=int, default=60)
    ap.add_argument('--full-evaluation', action='store_true',
                    help='evaluate every tag on every cache update, as before v0.58 (VOLTRUS_FULL_EVALUATION=1)')
    ap.add_argument('--out')
    a = ap.parse_args()
    a.bin = os.path.abspath(a.bin)
    work = tempfile.mkdtemp(prefix='script-bench-')
    sim_port, http_port = free_port(), free_port()
    procs = []
    try:
        sim_log = os.path.join(work, 'sim.log')
        procs.append(subprocess.Popen([os.path.join(a.bin, 'opcua-sim'), '--port', str(sim_port), '--tags', str(a.tags),
                                       '--rate-ms', str(a.rate_ms), '--change-pct', str(a.change_pct)], cwd=work,
                                      stdout=open(sim_log, 'w'), stderr=subprocess.STDOUT, start_new_session=True,
                                      env={**os.environ, 'NO_COLOR': '1'}))
        ns = wait_for(sim_log, r'has index (\d+)', 60).group(1)
        with open(os.path.join(work, 'voltrus.yaml'), 'w') as f:
            f.write(f'server_port: {http_port}\nserver_host: "127.0.0.1"\ndb_path: "bench.db"\ncookie_secure: false\ndevices: []\n')
        srv_log = os.path.join(work, 'server.log')
        srv = subprocess.Popen([os.path.join(a.bin, 'voltrus'), 'voltrus.yaml'], cwd=work, stdout=open(srv_log, 'w'),
                               stderr=subprocess.STDOUT, start_new_session=True,
                               env={**os.environ, 'NO_COLOR': '1', 'VOLTRUS_BENCH_STATS': '1',
                                    'VOLTRUS_BENCH_LATENCY_TAG': 'send_time',
                                    'VOLTRUS_FULL_EVALUATION': '1' if a.full_evaluation else '0'})
        procs.append(srv)
        api = Api(f'http://127.0.0.1:{http_port}')
        for _ in range(600):
            try:
                urllib.request.urlopen(api.base + '/api/v1/health', timeout=1)
                break
            except (urllib.error.URLError, ConnectionError):
                time.sleep(0.05)
        pw = open(os.path.join(work, 'initial-admin-password')).read().strip()
        r = api.call('POST', '/api/v1/auth/login', {'username': 'admin', 'password': pw})
        if r.get('must_change_password'):
            api.call('POST', '/api/v1/auth/change-password', {'old_password': pw, 'new_password': 'bench-Pa55word!'})
            api.call('POST', '/api/v1/auth/login', {'username': 'admin', 'password': 'bench-Pa55word!'})
        nodes = ["  - {node_id: 'ns=%s;s=Bench.SendTime', name: send_time}" % ns]
        nodes += ["  - {node_id: 'ns=%s;s=Bench.T%06d', name: t%06d}" % (ns, k, k) for k in range(a.tags)]
        yaml = '\n'.join(['format: voltrus-project/1', 'opcua_devices:', '- name: bench0',
                          f'  url: opc.tcp://127.0.0.1:{sim_port}', f'  interval_ms: {a.rate_ms}', '  enabled: true',
                          '  nodes:'] + nodes) + '\n'
        api.call('POST', '/api/v1/project/import', raw=yaml, ctype='application/yaml')
        dev = [d for d in api.call('GET', '/api/v1/opcua/devices') if d['name'] == 'bench0'][0]
        for k in ['send_time'] + [f't{k:06d}' for k in range(a.tags)]:
            api.call('POST', '/api/v1/data-sources', {'key': k, 'name': k, 'source_type': 'opcua', 'device_id': str(dev['id'])})
        api.call('POST', f"/api/v1/opcua/devices/{dev['id']}/start")
        wait_for(srv_log, r'created \d+/\d+ monitored items', 180)
        time.sleep(a.warmup)

        def window():
            c0, l0 = cpu_secs(srv.pid), os.path.getsize(srv_log)
            s0 = {s['name']: s for s in api.call('GET', '/api/v1/scripts/services')}
            t0 = time.time()
            time.sleep(a.window)
            c1, l1 = cpu_secs(srv.pid), os.path.getsize(srv_log)
            s1 = {s['name']: s for s in api.call('GET', '/api/v1/scripts/services')}
            secs = time.time() - t0
            changes = sum(s['changes'] - s0.get(n, {}).get('changes', 0) for n, s in s1.items())
            cb_us = sum(s['callback_micros_total'] - s0.get(n, {}).get('callback_micros_total', 0) for n, s in s1.items())
            return {'secs': secs, 'cpu_s': c1 - c0, 'changes': changes, 'callback_us': cb_us, 'services': s1,
                    'cache_lat': log_values(srv_log, l0, l1, r'opcua_bench latency_ms=(-?[\d.]+)'),
                    'script_lat': log_values(srv_log, l0, l1, r'script lat: lat (-?[\d.]+)')}

        base = window()
        per = a.tags // a.scripts
        for i in range(a.scripts):
            keys = [f't{k:06d}' for k in range(i * per, (i + 1) * per)]
            src = ('var n = 0, sum = 0;\ntags.subscribe(%s, function (v, info, key) { n++; sum += v; });' % json.dumps(keys))
            api.call('POST', '/api/v1/scripts', {'name': f's{i:03d}', 'source': src})
        api.call('POST', '/api/v1/scripts', {'name': 'lat', 'source':
                 "tags.subscribe('send_time', function (v) { log('lat', Date.now() - v); });"})
        for _ in range(300):
            st = api.call('GET', '/api/v1/scripts/services')
            if len([s for s in st if s['state'] == 'running']) == a.scripts + 1:
                break
            time.sleep(0.2)
        time.sleep(a.warmup)
        run = window()
        lat = [s['latency_ms'] for s in run['services'].values() if s.get('latency_ms')]
        result = {
            'evaluation': 'full' if a.full_evaluation else 'changed', 'tags': a.tags, 'scripts': a.scripts, 'rate_ms': a.rate_ms, 'change_pct': a.change_pct, 'window_s': round(run['secs'], 1),
            'changes_per_s': round(run['changes'] / run['secs'], 1),
            'cpu_pct_without_scripts': round(100 * base['cpu_s'] / base['secs'], 2),
            'cpu_pct_with_scripts': round(100 * run['cpu_s'] / run['secs'], 2),
            'cost_us_per_change': round(1e6 * (run['cpu_s'] - base['cpu_s'] * run['secs'] / base['secs']) / max(1, run['changes']), 2),
            'callback_us_per_change': round(run['callback_us'] / max(1, run['changes']), 2),
            'dispatch_latency_ms_median_of_services': {k: pct([l[k] for l in lat if l[k] is not None], 50) for k in ('p50', 'p95', 'p99')},
            'send_to_callback_ms': {'p50': pct(run['script_lat'], 50), 'p95': pct(run['script_lat'], 95), 'p99': pct(run['script_lat'], 99), 'n': len(run['script_lat'])},
            'send_to_cache_ms': {'p50': pct(run['cache_lat'], 50), 'p95': pct(run['cache_lat'], 95), 'p99': pct(run['cache_lat'], 99), 'n': len(run['cache_lat'])},
            'errors': sum(s['errors'] for s in run['services'].values()),
        }
        line = json.dumps(result)
        print(line)
        if a.out:
            with open(a.out, 'a') as f:
                f.write(line + '\n')
    finally:
        for p in procs:
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        for p in procs:
            try:
                p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)


if __name__ == '__main__':
    sys.exit(main())
