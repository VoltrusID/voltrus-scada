# voltrus-plant-sim changelog

## 0.1.0 (2026-12-29)

- First release: a Rust port of `plant-sim.py` (with `line.py` and `verticals.py`), the demo plant behind
  demo.voltrus.id and the public test servers. It serves the same ports and protocols: Modbus TCP on 5030 (WTP
  tags at 0, the four vertical sites at 1000–4000, the Victron GX on unit IDs 100/227/225, the Mitsubishi labeller at
  D5000), S7comm on 5102 and 5103, and EtherNet/IP on 5144. The process model is the same.
- Uses about 2 MB of memory instead of the Python simulator's 20 MB.
- `tests/compare.py` runs both simulators with the noise off and a fixed clock. It checks that every model value and
  every Modbus, S7 and EtherNet/IP response (including malformed requests and writes) is identical.
