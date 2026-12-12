#!/usr/bin/env python3
"""Disk writes and CPU of a running build over a window while bench/e2e-latency/idle.mjs serves
its Modbus device (100 tags, background changes once a second): measure_io.py <unit> <modbus port>
[window s]. Reads /proc/<pid>/io (write_bytes reach the block layer; syscw = write calls) and the
unit's cgroup cpu.stat."""
import json, subprocess, sys, time
from pathlib import Path

unit, port = sys.argv[1], sys.argv[2]
window = int(sys.argv[3]) if len(sys.argv) > 3 else 120
pid = subprocess.check_output(["systemctl", "--user", "show", "-p", "MainPID", "--value", unit], text=True).strip()
cg = Path("/sys/fs/cgroup") / subprocess.check_output(
    ["systemctl", "--user", "show", "-p", "ControlGroup", "--value", unit], text=True).strip().lstrip("/")
here = Path(__file__).resolve().parent
srv = subprocess.Popen(["node", "idle.mjs", "--port", port, "--warmup-s", str(window + 60), "--window-s", "1",
                        "--cgroup", str(cg)], cwd=here.parent / "e2e-latency",
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def snap():
    io = dict(l.split(": ") for l in Path(f"/proc/{pid}/io").read_text().splitlines())
    cpu = dict(l.split() for l in (cg / "cpu.stat").read_text().splitlines())
    return int(io["write_bytes"]), int(io["syscw"]), int(cpu["usage_usec"]), time.time()


time.sleep(30)  # warm-up
a = snap()
time.sleep(window)
b = snap()
srv.terminate()
dt = b[3] - a[3]
print(json.dumps({
    "unit": unit, "window_s": round(dt),
    "disk_write_kib_per_s": round((b[0] - a[0]) / 1024 / dt, 1),
    "write_calls_per_s": round((b[1] - a[1]) / dt, 1),
    "cpu_pct_of_one_core": round((b[2] - a[2]) / 1e6 / dt * 100, 2),
}))
