"""Reads Telegraf's line protocol output (outputs.file to stdout) and prints the lines bench.py reads.

    telegraf --config bench.conf | python -I telegraf_sink.py --tags 10000
    telegraf --config bench.conf --debug 2>&1 | python -I telegraf_sink.py --tags 10000 --discard

--discard: Telegraf sends every metric to outputs.discard; values are counted from its debug log
("[outputs.discard] Wrote batch of N metrics"), which costs no serialisation per value. No latency then.

Runs outside the measured process: Telegraf's own cost ends at serialising each metric and writing it to the
pipe. Every metric line of the opcua_listener input is one value. Prints "OPC-UA device bench0 created N/N
monitored items" once every tag has delivered a value (Telegraf does not log item creation), then
"opcua_bench delivered=..." once a second and "opcua_bench latency_ms=..." for every SendTime value.
"""
import argparse
import os
import re
import sys
import threading
import time

SEND_TIME = re.compile(rb'send_time=([-\d.e+]+)')
NAME = re.compile(rb'^\S+ (\w+)=', re.M)
BATCH = re.compile(rb'\[outputs\.discard\] Wrote batch of (\d+) metrics')


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--tags', type=int, required=True)
    ap.add_argument('--discard', action='store_true')
    a = ap.parse_args()
    state = {'delivered': 0}
    seen = set()
    out = sys.stdout

    def stats():
        while True:
            time.sleep(1)
            out.write(f"opcua_bench delivered={state['delivered']} superseded=0 allocs=0\n")
            out.flush()

    threading.Thread(target=stats, daemon=True).start()
    # Whole lines in large reads: counting newlines keeps up with Telegraf at 100,000+ values/s.
    rest = b''
    while True:
        chunk = os.read(0, 1 << 20)
        if not chunk:
            break
        data = rest + chunk
        cut = data.rfind(b'\n') + 1
        data, rest = data[:cut], data[cut:]
        if a.discard:
            state['delivered'] += sum(int(n) for n in BATCH.findall(data))
        else:
            state['delivered'] += data.count(b'\n')
        pos = data.find(b'send_time=')
        while pos >= 0:
            m = SEND_TIME.match(data, pos)
            if m:
                out.write(f'opcua_bench latency_ms={time.time() * 1000 - float(m.group(1)):.1f}\n')
                out.flush()
            pos = data.find(b'send_time=', pos + 1)
        if seen is not None:
            seen.update(NAME.findall(data))
            if len(seen) >= a.tags or (a.discard and state['delivered'] >= a.tags):
                out.write(f'OPC-UA device bench0 created {a.tags}/{a.tags} monitored items\n')
                out.flush()
                seen = None


if __name__ == '__main__':
    main()
