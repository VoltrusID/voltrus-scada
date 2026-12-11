# Machine change to painted browser frame

A harness that measures how long a web HMI takes to show a value that changed on the machine,
for any product that polls a Modbus TCP device and shows the value in a browser. Results and
reading: [docs/benchmarks/e2e-latency.md](../../docs/benchmarks/e2e-latency.md).

- **Start:** the harness changes holding register 0 of its own Modbus TCP server
  ([`modbus-server.mjs`](modbus-server.mjs)) at a random moment inside a second, and takes t0 just
  before the change.
- **Then:** the product polls the register at the configured interval, processes the value and
  pushes it to its web client.
- **End:** the probe element in headless Chromium shows the new value (a `MutationObserver`),
  timed at the next `requestAnimationFrame` callback.

The Modbus server, the browser and the product run on one host, so every time comes from one
clock. Each sample also records:

- **first read:** when the product first read the register after the change (the Modbus server
  logs it), which splits the sample into waiting for the poll and the product's own path;
- **received:** the first WebSocket message the page got after that read (an approximation: a
  background tag's message can arrive first).

Registers 1–99 are background tags that change once a second, so the product has traffic
besides the probe. The probe takes values 100–899, never the same twice in a row.

## Run it

Node 22 or later and a Chromium build (`CHROMIUM=/path/to/chrome-headless-shell`, or Playwright's
own browser).

```bash
cd bench/e2e-latency
npm install            # playwright-core only
node e2e-latency.mjs --product voltrus --password '<admin password>' --changes 100 \
  --cgroup /sys/fs/cgroup/<the product's cgroup> --out ../../docs/benchmarks/e2e-latency/<date>/voltrus-r1.json
node summarize.mjs ../../docs/benchmarks/e2e-latency/<date>/*-r?.json
```

Options: `--changes` (100), `--tags` (100), `--port` (the adapter's port), `--background-ms` (1000),
`--url`, `--version` (recorded as is), `--cgroup` (CPU and memory of the product over the window,
read like `docker stats`), `--verbose`.

## Product setups

Each product polls its own port (Voltrus `127.0.0.1:5502`, Node-RED `5503`, FUXA `5504`, Ignition `5505`, so products
left running never read the server of another product's run), unit 1, holding registers 0–99 every 50 ms, and shows one
tile, widget or text per tag on one page. The probe is tag 0, named `probe`.

| Product | Setup | Page measured |
|---|---|---|
| Voltrus SCADA | Release binary; `python3 setups/voltrus-config.py <dir>` writes `voltrus.yaml`; start `voltrus voltrus.yaml` in that directory, sign in once and change the admin password | Overview, Grid view (the operator dashboard after sign-in) |
| Node-RED + Dashboard 2.0 | `npm i node-red@4 @flowfuse/node-red-dashboard node-red-contrib-modbus@5.26.0`; `python3 setups/nodered-flows.py <dir>`; `node node_modules/node-red/red.js -s settings.js -u <dir>` | `/dashboard/page1` |
| Ignition (Perspective) | `docker run -d --network host -e ACCEPT_IGNITION_EULA=Y -e IGNITION_EDITION=standard -e GATEWAY_ADMIN_USERNAME=admin -e GATEWAY_ADMIN_PASSWORD=… inductiveautomation/ignition:8.3` (trial mode); `python3 setups/ignition/ignition-setup.py <dir>`; copy `<dir>/Fast50` into `data/config/resources/core/ignition/tag-group/default/` and restart the gateway; `IGNITION_PASSWORD=… node setups/ignition/ignition-api.mjs <dir>/calls.json` (device, tags, project) | `/data/perspective/client/bench` |
| FUXA | `docker run -d --network host frangoteam/fuxa:latest`; install the `modbus-serial` plugin (Settings › Plugins, or `POST /api/plugins`); `python3 setups/fuxa-project.py` and `POST /api/project` | The start view (`/home`) |

`node-red-contrib-modbus` 5.26.0 is the newest release whose dependencies all come from the npm
registry; later releases fetch `@openp4nr/modbus-serial` from an outside tarball URL.

Products are run in a cgroup of their own (`systemd-run --user --scope -u <name>`, or a Docker
container) so `--cgroup` can read their CPU and memory.

## Adding a product

Add an adapter to [`adapters.mjs`](adapters.mjs): `open()` signs in and opens the page,
`probeSelector` names the element that shows the probe (`markTile()` finds the smallest tile that
contains the tag name and a number and marks it). The harness never changes the product's page
beyond that marker attribute.

## Idle footprint

[`idle.mjs`](idle.mjs) runs the same Modbus server (background tags changing once a second) with no
browser, waits for a warm-up and reads the product's cgroup over a window:

```bash
node idle.mjs --cgroup /sys/fs/cgroup/<the product's cgroup> --port 5502 --warmup-s 120 --window-s 60 \
  --label "Voltrus SCADA 0.56.2, 100 tags at 1 s" --out idle-voltrus.json
```

For the idle runs each product polled every 1 s: `voltrus-config.py <dir> 1000`,
`nodered-flows.py <dir> 1000`, `fuxa-project.py 1000`.
