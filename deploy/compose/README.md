# Voltrus SCADA with Docker Compose

| File | What it runs |
|---|---|
| `compose.yaml` | One node (Core or Enterprise image), one volume. |
| `compose.pair.yaml` | A hot standby pair on one Docker host: two nodes, the arbiter witness, a router. Enterprise image. |
| `compose.node.yaml` | One node of a pair on its own machine (the real deployment: hosts A and B). |
| `compose.witness.yaml` | The third machine of a two-host pair: witness and router. |
| `config.pair.yaml` | The config template of both pair nodes (rendered on every start). |
| `Caddyfile` | The router: operators to the active node, read-only screens to any ready node. |
| `upgrade-pair.sh` | Ordered upgrade of a pair: standby, switchover, the other node. |
| `.env.example` | Every setting; copy it to `.env`. |

The image, its volume and its settings are described in [docs/docker.md](../../docs/docker.md). For
Kubernetes use the Helm chart (`deploy/helm/voltrus-scada`), for an air-gapped site the offline
bundle (`deploy/bundle`), which carries this directory too.

## One node

```bash
cp .env.example .env            # VOLTRUS_IMAGE, VOLTRUS_HTTP_PORT
docker compose up -d --wait
docker compose exec voltrus cat /data/initial-admin-password
```

- **Image:** `VOLTRUS_IMAGE` takes a tag or a digest. Pin the digest
  (`ghcr.io/voltrusid/scada@sha256:...`, published with every release) so the site runs exactly the
  image you tested.
- **Health:** the container health check is liveness (`/api/v1/health/live`). A load balancer or
  script should use readiness, `/api/v1/health/ready`, which is 503 while the node starts, drains or
  cannot reach its database. Docker does not restart an unhealthy container; `restart:
  unless-stopped` covers a crash.
- **Stop:** `docker compose stop` sends SIGTERM. Readiness turns 503, the server keeps answering for
  `VOLTRUS_SHUTDOWN_DELAY_MS` (0 here: nothing routes around a lone node), asks browsers to
  reconnect, and writes its last samples. `stop_grace_period` (20 s) must stay at least that delay
  plus 20 s.
- **Upgrade:** change `VOLTRUS_IMAGE` and run `docker compose up -d --wait`. The old process stops
  before the new one opens the database, so the screens show their last values and a reconnecting
  badge for a few seconds (measured with this file: 1.3–2.9 s without answers,
  [upgrade-availability.md](../../docs/benchmarks/upgrade-availability.md#docker-compose-no-kubernetes)).
  No downtime needs a pair.
- **Devices** on the plant network are reached through Docker's bridge. BACnet/IP broadcasts and
  devices on the Docker host itself need `network_mode: host` (docs/docker.md, "Reaching devices").

## Hot standby pair on one host

Hot standby is an Enterprise feature, so `VOLTRUS_IMAGE` must be an image with the Enterprise binary.
No Enterprise image is published yet; build one from an Enterprise release binary with the
Dockerfile's `prebuilt` target.

```bash
cp .env.example .env            # VOLTRUS_IMAGE (Enterprise), VOLTRUS_AUTH_SECRET, VOLTRUS_HA_SECRET
docker compose -f compose.pair.yaml up -d --wait
docker compose -f compose.pair.yaml exec voltrus-0 cat /data/initial-admin-password
```

- `voltrus-0` starts as the primary and `voltrus-1` as the standby (`VOLTRUS_HA_POD_INDEX`, see
  `deploy/docker/entrypoint.sh`). After the first start each node keeps its role in its database and
  the pair decides.
- The witness (`voltrus --ha-witness`) holds the active node's lease, so a broken link never leaves two
  active nodes.
- The **router** (Caddy) publishes two addresses:
  - `VOLTRUS_HTTP_PORT` (3000) for operators: only the node whose `/api/v1/health/ready?role=active`
    answers 200, which is the active node and not while it drains;
  - `VOLTRUS_VIEW_PORT` (3010) for wallboards and read-only screens: any ready node.
- Each node is also published on localhost (3001, 3002) for administration and `upgrade-pair.sh`.
- One host is one failure domain. Use this file to try the pair, for a lab, or where the host's own
  redundancy covers you. A real pair puts the nodes on two machines.

Check it: `curl -s localhost:3001/api/v1/ha/active` answers 200 on the active node and 503 on the
standby; `GET /api/v1/ha/status` (signed in) shows `sync_state: streaming` on the standby.
A controlled switchover is `POST /api/v1/ha/force-failover` as an admin on either node.

## Two hosts (the real deployment)

```
host A: compose.node.yaml    VOLTRUS_NODE_INDEX=0  VOLTRUS_PEER_ADDRESS=host-b:7901  VOLTRUS_WITNESS_ADDRESS=host-c:7902
host B: compose.node.yaml    VOLTRUS_NODE_INDEX=1  VOLTRUS_PEER_ADDRESS=host-a:7901  VOLTRUS_WITNESS_ADDRESS=host-c:7902
host C: compose.witness.yaml VOLTRUS_UPSTREAMS="host-a:3000 host-b:3000"
```

1. Copy this directory to each host. Every host's `.env` has the same `VOLTRUS_IMAGE`,
   `VOLTRUS_AUTH_SECRET` and `VOLTRUS_HA_SECRET` (`openssl rand -hex 32` each); hosts A and B have the
   same `config.pair.yaml`. Add the lines above.
2. Firewall: 7901 between A and B only, 7902 from A and B to C, 3000 to operators.
3. Start C (`docker compose -f compose.witness.yaml up -d`), then A, then B
   (`docker compose -f compose.node.yaml up -d --wait`).
4. Operators use `http://host-c:3000`. Machine C matters as much as A and B: if the witness is gone,
   the active node cannot renew its lease and stops acting (fenced), and the standby cannot take
   over either. That is the arbiter's design (no two active nodes under any partition; Enterprise
   `docs/enterprise/hot-standby.md`, "Choosing the witness"). Give C its own power and network path
   and monitor it. Instead of the router you can use keepalived, a load balancer or DNS with a health
   check on `/api/v1/health/ready?role=active`; then start only the witness on C (`up -d witness`).

## Upgrading a pair

Change `VOLTRUS_IMAGE` (on every host), then:

```bash
VOLTRUS_ADMIN_PASSWORD=... ./upgrade-pair.sh
```

The script recreates the standby, waits until it is ready and streaming, switches over
(`POST /api/v1/ha/force-failover`, checked with `GET /api/v1/ha/active`), recreates the other node,
waits until it streams, then recreates the witness and router if their settings changed. It is the
same order as the Helm chart's `upgrade-pair.sh`. It switches over once even when nothing changed.

- It talks to the nodes over HTTP (`NODE0_URL`, `NODE1_URL`; default the localhost ports of
  `compose.pair.yaml`) and recreates them with `NODE0_UP` / `NODE1_UP`. For two hosts, for example:

  ```bash
  NODE0_URL=http://host-a:3000 NODE1_URL=http://host-b:3000 \
  NODE0_UP="ssh host-a 'cd /opt/voltrus && docker compose -f compose.node.yaml up -d --wait'" \
  NODE1_UP="ssh host-b 'cd /opt/voltrus && docker compose -f compose.node.yaml up -d --wait'" \
  WITNESS_UP="ssh host-c 'cd /opt/voltrus && docker compose -f compose.witness.yaml up -d'" \
  VOLTRUS_ADMIN_PASSWORD=... ./upgrade-pair.sh
  ```

- Compose recreates a container only when its settings changed. After editing only
  `config.pair.yaml`, run with `FORCE_RECREATE=1`.
- Never upgrade both nodes at once (`docker compose up -d` on the whole pair file does): both restart
  together and nothing serves.

Measured in the lab with `compose.pair.yaml` on one host, 3 runs: no failed request through the
router, switchover 318–319 ms, about 10 s for the whole script. The router checks the nodes once a
second, so for up to a second after the switchover it can still send a request to the node that has
just become standby: reads are answered there, a control action would be refused (0.5 s in 2 of 3
runs). Details: [upgrade-availability.md](../../docs/benchmarks/upgrade-availability.md#docker-compose-no-kubernetes).
