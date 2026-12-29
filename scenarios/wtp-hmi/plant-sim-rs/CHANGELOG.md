# voltrus-plant-sim changelog

## 0.2.0 (2026-12-29)

- The Rust simulator is now the only one: `plant-sim.py`, `line.py` and `verticals.py` are gone, so a change to the
  plant model or a tag table is made in one place.
- New `voltrus-plant-sim tags` prints the tag tables of the vertical sites and the packaging line as JSON: names,
  units, ranges, alarm limits, decimals, devices and PLC address maps. `seed.py` builds the demo project from it
  instead of importing the Python modules. The tables live in `src/tags.rs`. The project `seed.py` creates is
  unchanged (checked against a v0.75.2 server: the seeded tags, devices, screens and equipment are identical).
- The Python comparison (`tests/compare.py`) is replaced by golden tests (`tests/golden.rs`, run by `cargo test`).
  Their fixtures were recorded from the Python simulator before it was removed: every model value after 1 to 7200
  steps, and every Modbus, S7 and EtherNet/IP response, including malformed requests and writes.
- Model, ports, registers and protocol responses are unchanged.

## 0.1.0 (2026-12-29)

- First release: a Rust port of `plant-sim.py` (with `line.py` and `verticals.py`), the demo plant behind
  demo.voltrus.id and the public test servers. It serves the same ports and protocols: Modbus TCP on 5030 (WTP
  tags at 0, the four vertical sites at 1000–4000, the Victron GX on unit IDs 100/227/225, the Mitsubishi labeller at
  D5000), S7comm on 5102 and 5103, and EtherNet/IP on 5144. The process model is the same.
- Uses about 2 MB of memory instead of the Python simulator's 20 MB.
- `tests/compare.py` runs both simulators with the noise off and a fixed clock. It checks that every model value and
  every Modbus, S7 and EtherNet/IP response (including malformed requests and writes) is identical.
