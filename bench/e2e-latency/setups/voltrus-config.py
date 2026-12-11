# Writes voltrus.yaml for the Voltrus SCADA setup of the latency benchmark: one Modbus TCP device
# (127.0.0.1:5502, unit 1) polled every 50 ms, 100 uint16 holding registers, tag 0 named "probe".
# Usage: python3 voltrus-config.py [dir] [interval_ms]
import sys, pathlib
out = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".")
interval = int(sys.argv[2]) if len(sys.argv) > 2 else 50
regs = "\n".join(f'      - name: "{"probe" if i == 0 else f"t{i:03d}"}"\n        address: {i}\n        type: "uint16"' for i in range(100))
(out / "voltrus.yaml").write_text(f'''server_port: 3200
server_host: "127.0.0.1"
db_path: "bench.db"
cookie_secure: false
devices:
  - id: "bench"
    ip: "127.0.0.1"
    port: 5502
    unit_id: 1
    interval_ms: {interval}
    endianness: "big"
    registers:
{regs}
''')
