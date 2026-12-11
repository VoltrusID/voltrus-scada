#!/usr/bin/env python3
"""Live endpoint benchmark (docs/custom-web-ui.md#measured): what one custom page receives.

    bench.py --bin target/release --tags 166 [--rate-ms 1000] [--change-pct 100] [--wave]
             [--deadband 0.5] [--min-interval-ms 0] [--warmup 15] [--window 60] [--out results.jsonl]

Starts `opcua-sim --tags N` (with --wave: values that move like a process signal, so a deadband has
something to cut), a Voltrus server on a fresh database, imports N OPC UA tags (send_time among them),
creates a viewer account, and runs client.mjs: sign in, page token, subscribe to every tag, count
frames, values and bytes per second and the latency per value over --window seconds. Prints one JSON
line and appends it to --out. Only the processes it started are stopped, by PID.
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

HERE = os.path.dirname(os.path.abspath(__file__))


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


def project_yaml(url, tags, rate_ms):
    out = ['format: voltrus-project/1', 'opcua_devices:',
           '- name: bench0', f'  url: {url}', f'  interval_ms: {rate_ms}', '  enabled: true', '  nodes:',
           "  - {node_id: 'ns=NS;s=Bench.SendTime', name: send_time}"]
    out += [f"  - {{node_id: 'ns=NS;s=Bench.T{k:06d}', name: t{k:06d}}}" for k in range(tags - 1)]
    return '\n'.join(out) + '\n'


def wait_for(path, regex, timeout):
    end = time.time() + timeout
    while time.time() < end:
        with open(path, errors='replace') as f:
            m = re.search(regex, f.read())
        if m:
            return m
        time.sleep(0.1)
    raise RuntimeError(f'timed out waiting for {regex!r} in {path}')


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--bin', required=True)
    ap.add_argument('--tags', type=int, required=True)
    ap.add_argument('--rate-ms', type=int, default=1000)
    ap.add_argument('--change-pct', type=float, default=100)
    ap.add_argument('--wave', action='store_true')
    ap.add_argument('--deadband', type=float)
    ap.add_argument('--min-interval-ms', type=int)
    ap.add_argument('--warmup', type=int, default=15)
    ap.add_argument('--window', type=int, default=60)
    ap.add_argument('--out')
    a = ap.parse_args()
    a.bin = os.path.abspath(a.bin)
    work = tempfile.mkdtemp(prefix='live-bench-')
    sim_port, http_port = free_port(), free_port()
    procs = []
    try:
        sim_cmd = [os.path.join(a.bin, 'opcua-sim'), '--port', str(sim_port), '--tags', str(a.tags - 1),
                   '--rate-ms', str(a.rate_ms), '--change-pct', str(a.change_pct)] + (['--wave'] if a.wave else [])
        sim_log = os.path.join(work, 'sim.log')
        procs.append(subprocess.Popen(sim_cmd, cwd=work, stdout=open(sim_log, 'w'), stderr=subprocess.STDOUT,
                                      env={**os.environ, 'NO_COLOR': '1'}, start_new_session=True))
        ns = wait_for(sim_log, r'has index (\d+)', 60).group(1)
        with open(os.path.join(work, 'voltrus.yaml'), 'w') as f:
            f.write(f'server_port: {http_port}\nserver_host: "127.0.0.1"\ndb_path: "bench.db"\n'
                    'cookie_secure: false\ndevices: []\n')
        srv_log = os.path.join(work, 'server.log')
        # The server logs the simulator-to-cache latency of send_time (VOLTRUS_BENCH_LATENCY_TAG), so the
        # page's latency can be split into what OPC UA takes and what the live endpoint adds.
        procs.append(subprocess.Popen([os.path.join(a.bin, 'voltrus'), 'voltrus.yaml'], cwd=work,
                                      stdout=open(srv_log, 'w'), stderr=subprocess.STDOUT,
                                      env={**os.environ, 'NO_COLOR': '1', 'VOLTRUS_BENCH_STATS': '1',
                                           'VOLTRUS_BENCH_LATENCY_TAG': 'send_time'}, start_new_session=True))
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
        api.call('POST', '/api/v1/project/import', raw=project_yaml(f'opc.tcp://127.0.0.1:{sim_port}', a.tags, a.rate_ms).replace('NS', ns),
                 ctype='application/yaml')
        for d in api.call('GET', '/api/v1/opcua/devices'):
            if d['name'].startswith('bench'):
                api.call('POST', f"/api/v1/opcua/devices/{d['id']}/start")
                # One tag (data source) per node: what a page subscribes to.
                for k in ['send_time'] + [f't{k:06d}' for k in range(a.tags - 1)]:
                    api.call('POST', '/api/v1/data-sources', {
                        'key': k, 'name': k, 'unit': 'ms' if k == 'send_time' else 'bar', 'source_type': 'opcua',
                        'device_id': str(d['id']), 'min_val': 0, 'max_val': 100, 'decimals': 2})
        wait_for(srv_log, r'created \d+/\d+ monitored items', 120)
        api.call('POST', '/api/v1/users', {'username': 'bench', 'password': 'bench-Initial-Pa55!', 'role': 'viewer'})
        viewer = Api(api.base)  # a new account changes its password at first sign-in
        viewer.call('POST', '/api/v1/auth/login', {'username': 'bench', 'password': 'bench-Initial-Pa55!'})
        viewer.call('POST', '/api/v1/auth/change-password',
                    {'old_password': 'bench-Initial-Pa55!', 'new_password': 'bench-Viewer-Pa55!'})
        cmd = ['node', os.path.join(HERE, 'client.mjs'), '--base', api.base, '--user', 'bench',
               '--password', 'bench-Viewer-Pa55!', '--warmup', str(a.warmup), '--window', str(a.window)]
        if a.deadband is not None:
            cmd += ['--deadband', str(a.deadband)]
        if a.min_interval_ms is not None:
            cmd += ['--min-interval-ms', str(a.min_interval_ms)]
        client = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        time.sleep(a.warmup + 3)  # sign-in and token first
        start = os.path.getsize(srv_log)
        time.sleep(a.window - 3)
        end = os.path.getsize(srv_log)
        stdout, stderr = client.communicate(timeout=180)
        if client.returncode != 0:
            raise RuntimeError(stderr[-2000:])
        with open(srv_log, errors='replace') as f:
            f.seek(start)
            cache_lat = sorted(float(x) for x in re.findall(r'opcua_bench latency_ms=(-?[\d.]+)', f.read(end - start)))
        pct = lambda xs, p: round(xs[min(len(xs) - 1, int(p / 100 * len(xs)))], 1) if xs else None
        result = {'tags_requested': a.tags, 'rate_ms': a.rate_ms, 'change_pct': a.change_pct, 'wave': a.wave,
                  **json.loads(stdout.strip().splitlines()[-1]),
                  'sim_to_cache_latency_ms': {'p50': pct(cache_lat, 50), 'p95': pct(cache_lat, 95), 'n': len(cache_lat)}}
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
