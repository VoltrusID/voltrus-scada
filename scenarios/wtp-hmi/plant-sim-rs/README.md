# voltrus-plant-sim

The demo plant behind demo.voltrus.id and the public test servers (demo-modbus, demo-opcua, demo-mqtt): a water
treatment plant, four vertical sites (solar with a Victron ESS, genset house, energy meters, booster pumps) and a
PET bottle packaging line, served over three protocols:

    voltrus-plant-sim [--port 5030] [--s7-filler 5102] [--s7-packer 5103] [--enip 5144]

- Modbus TCP on `--port`: WTP tags from 0, the vertical sites at 1000/2000/3000/4000 (float32 big-endian), the
  Victron GX services on unit IDs 100/227/225, the Mitsubishi iQ-R labeller at D5000.
- S7comm on `--s7-filler` (S7-1500, DB1) and `--s7-packer` (S7-1200, DB1 + DB20 for the G120 drive).
- EtherNet/IP on `--enip` (Omron NJ capper, CIP symbolic tags `Capper_*`).

This crate is the single source of truth for the plant model and the tag tables. `src/tags.rs` holds the names,
units, ranges, alarm limits and decimals of the vertical sites and the packaging line. `../seed.py` builds the demo
project from them through

    voltrus-plant-sim tags      # JSON: tag metadata, devices, register and PLC address maps

so the seeded project and the simulator cannot disagree. The WTP's own tags are in `src/plant.rs` (`TAGS`, the
register map) and `seed.py` (names, limits, screens).

## Tests

    cargo test --release

Besides the unit tests, `tests/golden.rs` runs the simulator with the noise off and the clock fixed
(`--test-steps N --test-epoch E`) and checks it against fixtures in `tests/fixtures/`: every model value after N steps,
the full set of Modbus, S7comm and EtherNet/IP exchanges (valid, invalid, writes followed by reads, malformed
frames), and the `tags` JSON. The fixtures were recorded from the original Python simulator. If you change the model,
a tag table or a protocol answer on purpose, regenerate them with `UPDATE_FIXTURES=1 cargo test --release` and review
the fixture diff in the PR. CI (`.github/workflows/plant-sim.yml`) runs the tests on every change under
`scenarios/wtp-hmi/`.

## Release

Bump `version` in Cargo.toml, add a CHANGELOG entry, and push the tag `plant-sim-vX.Y.Z`. The workflow attaches a
static `x86_64-unknown-linux-musl` binary and its SHA-256 to the GitHub release. The demo host runs it as
`/opt/voltrus-scada/voltrus-plant-sim` (systemd unit `voltrus-scada-plant`); `seed.py` finds it next to itself.
