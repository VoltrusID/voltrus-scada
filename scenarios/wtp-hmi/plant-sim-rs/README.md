# voltrus-plant-sim

A Rust port of the WTP demo plant simulator in `../plant-sim.py` (with `../line.py` and `../verticals.py`). It runs
the demo plant on demo.voltrus.id and feeds the public test servers. The command-line options, ports, registers,
protocols and process model are the same as the Python version's:

    voltrus-plant-sim [--port 5030] [--s7-filler 5102] [--s7-packer 5103] [--enip 5144]

The Python files stay the source of truth: `seed.py` still reads the tag tables from them. **When you change the
model or a tag table in Python, make the same change here.** Then run the comparison, which needs Python 3.11:

    cargo build --release
    python3.11 tests/compare.py target/release/voltrus-plant-sim

It steps both simulators with the noise off and the clock fixed, then compares every value. Next it sends the same
Modbus, S7comm and EtherNet/IP requests to both and checks that every response is identical, byte for byte. CI
(`.github/workflows/plant-sim.yml`) runs it on every change under `scenarios/wtp-hmi/`.

Release: bump `version` in Cargo.toml, add a CHANGELOG entry, and push the tag `plant-sim-vX.Y.Z`. The workflow
attaches a static `x86_64-unknown-linux-musl` binary to the GitHub release.
