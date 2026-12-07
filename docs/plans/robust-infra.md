# Plan: robust infrastructure for Voltrus SCADA (Core + Enterprise)

Status (2026-12-08): layers 0–2 (compose files included) and E2–E4 built and measured, and CI image
publishing added, on branch `feat/robust-infra` in `voltrus-scada` (Core) and `voltrus-scada-enterprise`
(Enterprise). E1 (`deploy.sh` readiness and rollback) and the installation-bound licence (S6) are built
in Enterprise; the licence's activation worker is not deployed yet (see the Enterprise
`docs/plans/robust-infra.md`). Results:
[docs/benchmarks/upgrade-availability.md](../benchmarks/upgrade-availability.md).

### Done

| Item | Where |
|---|---|
| 0.1 liveness/readiness, `x-voltrus-version` | `src/health/probes.rs`, `src/api/mod.rs` |
| 0.2 drain + 1012 reconnect (server and client) | `src/lifecycle.rs`, `src/app.rs`, `src/api/websocket.rs`, `client/src/api/websocket.ts` |
| 0.3 schema ledger, `voltrus db migrations` | `src/storage/schema/ledger.rs`, `src/cli.rs` |
| 0.4 historian store-and-forward | `src/history_buffer.rs`, `src/app.rs` |
| 0.5 design-history maintenance only on the active node | `src/storage/design_history.rs` |
| 0.6 systemd stop timeout, watchdog | `deploy/voltrus.service`, `src/app.rs` |
| 0.7 config template + pair settings in the entrypoint | `deploy/docker/entrypoint.sh` (+ tests) |
| Layer 1: offline bundle (OCI layouts, digests, SHA256SUMS, install.sh), carrying the compose files too | `deploy/bundle/` |
| Layer 1: compose files (single node; pair on one host with witness and Caddy router; two-host variant) and the ordered compose pair upgrade | `deploy/compose/` |
| CI publishing of the image: `ghcr.io/voltrusid/scada`, built once from the release's musl binaries (amd64, arm64), pushed by digest, multi-arch index, build provenance, digest attached to the release | `.github/workflows/release.yml` (jobs `image`, `image-publish`), `docs/docker.md` |
| Layer 2: Helm chart (single / pair, witness, PDB, label routing, upgrade hook), GitOps example | `deploy/helm/voltrus-scada/`, `deploy/gitops/` |
| E2 pod role label (+ the partner's, for a frozen former active) | enterprise `enterprise/src/ha/kube.rs` |
| E3 reconnect on demotion | enterprise `enterprise/src/ha/node.rs` |
| E4 ledger tables node-local, core bumped | enterprise `enterprise/src/ha/store.rs`, `core` |
| Lab and measurements | `scripts/lab/`, `docs/benchmarks/` |

E1 and S6 are tracked in the Enterprise plan (`docs/plans/robust-infra.md` there). The image workflow has not run on GitHub yet: it runs on the next version tag
(checked with actionlint 1.7.12 and by reading). No Enterprise image is published. The compose pair
was run and measured on one Docker host with a locally built `voltrus-ha-test-node` image (3 ordered
upgrades, no failed request); the two-host files were checked with `docker compose config` only, not
run on separate machines. The offline bundle with the compose files was built, installed into a
local registry (`SKIP_HELM=1`) and started from the bundle's `compose.yaml` by digest.

Where the build differs from the plan below: the ledger command is `voltrus db migrations` (not
`voltrus migrate status`); readiness reports the ledger as `schema` (with `newer_binary_seen`) but
does not turn 503 on it; the historian queue (`history_buffer.queued_rows`, `dropped_rows`) is
reported in `/api/v1/health/ready` only, not in `/metrics`.

Goal: a plant can install Voltrus SCADA declaratively (OCI image, compose bundle, Helm chart),
air-gapped, from a local registry. It can upgrade it through GitOps, and the operator view never
goes blind during an upgrade or a failover. Each claim gets a script and a measurement.

Patterns reused from the grid control-centre infra lab (`control-centre-infra-lab`, read only):

- main/backup with an arbiter, a lease and fencing (`app/ccl/fe.py`);
- hand-over on SIGTERM plus a shutdown grace;
- ordered rollouts (standby first);
- an offline bundle of OCI layouts with `SHA256SUMS`;
- "build once, promote the same digest";
- a probe every 0.25 s during the upgrade (`tools/upgrade_probe.py`), with results kept as CSV next
  to the method.

The sibling OpexMX plan (`opexmx-app` branch `feat/onprem-robust-infra`, `docs/plans/onprem-robust-infra.md`)
contributes the liveness/readiness split, the drain sequence and the licence options table.

## 0. How Voltrus SCADA is deployed today

Voltrus SCADA is on-prem only. Every install is one process with one SQLite file.

- **Binary:** release archives per platform (`.github/workflows/release.yml`, enterprise `release.sh`),
  run under systemd (`deploy/voltrus.service`) or as a Windows/macOS service (`README.md:389-420`).
- **Container:** `Dockerfile:14-59`, a three-stage build that ends in a static musl binary on Alpine
  (uid 10001, `VOLUME /data`, port 3000). It has a `HEALTHCHECK` on `/api/v1/health`. CI builds and
  smoke-tests the image (`.github/workflows/ci.yml:136-168`), but no image is published
  (`README.md:183`, `docs/docker.md`).
- **Enterprise install:** `deploy/deploy.sh:13-69` downloads a tarball from R2, stops the service,
  unpacks over `/opt/voltrus` and restarts. There is no rollback. Its health URL `/api/health` does
  not exist; the SPA fallback answers 200 for any extension-less path (`src/api/ui.rs:98-104`), so
  the check always passes.
- **State:** a single SQLite file holds configuration, historian, alarms, users and the licence
  (`src/storage/mod.rs:112`, one `Arc<Mutex<Connection>>`, WAL). Archive, snapshots and reports are
  files beside it. There is no Postgres backend.
- **Air-gapped is a stated target:** "Self-hosted … no cloud account" (`README.md:3-5`); "nothing is
  installed or downloaded when … the machine has no internet" (`README.md:336-337`); licensing is
  fully offline (`voltrus-scada-enterprise/docs/enterprise/licensing.md:49-50, 97-99`).
- **There is no Helm chart, no k8s manifest and no production compose file.**

### What already exists for redundancy

Much of the lab's main/backup design already exists here, as a licensed add-on:

- Core has a node-role switch (`src/node_role.rs:1-90`). On a passive node, history, alarms,
  retention, egress, OEE, the command queue and flows skip their work. Device writes are refused,
  pollers run only if `standby_polling`, and the HTTP API is read-only
  (`src/api/mod.rs:379-398`).
- Enterprise hot standby (`voltrus-scada-enterprise/enterprise/src/ha/`, about 6.2k lines,
  `docs/enterprise/hot-standby.md`) provides:
  - a primary/standby pair over TLS 1.3 (port 7901), HMAC-authenticated;
  - logical row replication from SQLite triggers into `ha_changelog`;
  - persisted epochs and an optional arbiter witness (`voltrus --ha-witness`, port 7902);
  - a controlled switchover (`POST /api/v1/ha/force-failover`) and a load-balancer probe
    (`GET /api/v1/ha/active`, 200 on the active node, 503 on the standby);
  - one licence for both nodes (`licensing/pair.rs`).
- Measured by the authors on 2026-11-16 (`hot-standby.md`, "Verified on 2026-11-16"): takeover 2.9 s
  after `kill -9`, switchover 327 ms. The lab below measures the pair again, in Kubernetes and Compose.

The lab used a Postgres advisory lock because its historian was Postgres. Voltrus keeps a
local SQLite file on each node and replicates between them, with the witness acting as the
arbiter. So **this plan does not add a second leader-election mechanism**. It packages the pair
for containers and Kubernetes, fixes the gaps below, and measures it.

## 1. Gaps, with evidence

### S1. No liveness/readiness split and no drain

- `GET /api/v1/health` always returns `"ok"` (`src/api/system.rs:39-51`).
  `/api/v1/health/detailed` returns 503 only when the HealthMonitor is on, and it is off by default
  (`src/models/config_types.rs:858`).
- On SIGTERM (`src/app.rs:145-191, 760-798`), the server runs a collab flush (5 s), then a final
  persistence pass (5 s), then stops accepting connections and drains for 3 s
  (`DRAIN_TIMEOUT`, `app.rs:194`).
  - It never reports itself as not ready first, so a Service or load balancer keeps sending new
    connections to a pod that is going away.
  - WebSockets are cut without a close code that tells the client to come back at once
    (`client/src/api/websocket.ts:136-137, 553-561`: backoff from 1 s).
- `deploy/voltrus.service` has `TimeoutStopSec=10`, shorter than the 13 s worst case above, so
  systemd can SIGKILL before the final persistence pass ends.

### S2. Migrations are not tracked

- `src/storage/schema/migrations.rs:4-5`: "Each migration is idempotent (uses IF NOT EXISTS / ignores
  errors on ALTER TABLE)". About 1,650 lines of `let _ = conn.execute_batch(...)` run on every open
  (`schema/mod.rs:9-12`).
- There is no `schema_migrations` table and no `user_version`. Nothing records which binary last
  opened the database, so a rollback to an older binary after an upgrade is silent.
- `let _ =` discards errors, so a migration that fails for a real reason (disk full, locked) is
  indistinguishable from "column already exists".

### S3. The historian drops samples when a write fails

- `src/app.rs:379-382`: on an `insert_batch` error the pass is logged and dropped
  (`history_filter.reset()`). The device cache holds only the latest value (`src/cache.rs:74-75`),
  so every sample between the failure and recovery is lost.
- There is no store-and-forward. Unpersisted samples (up to `persist_interval_secs`, default 5 s)
  are also lost at a crash or failover (`hot-standby.md:175-177`). That loss is inherent and
  documented; the write-error loss is not.

### S4. Background jobs that ignore the node role

- Design-history maintenance (`src/storage/design_history.rs:2272-2288`, started at `app.rs:460`)
  writes on a passive node. With logical replication, a passive node that writes its own rows
  diverges from its primary.
- Other unguarded loops (rate-limiter cleanup at `app.rs:576`, the audit writer, OIDC/SAML metadata
  refresh) are local or read-only, so they are fine.

### S5. No packaging for containers or clusters

- No published image, no compose bundle, no chart, no offline bundle.
- The pair needs a different `config.yaml` per node (`ha.node_id`, `role`, `bind_address`,
  `peer_address`, `hot-standby.md:24-30`). The image's entrypoint
  (`deploy/docker/entrypoint.sh:12-20`) writes one fixed config on first start.
- The pair has no shared address (`hot-standby.md:33-37`). In Kubernetes something must route
  operators to the active node and keep read-only screens on either node.

### S6. The licence in containers and pods (Enterprise; decided and built since, see the Enterprise plan)

- The fingerprint has five components and three must match
  (`enterprise/src/licensing/fingerprint.rs:15, 63-74, 91-207`): hostname (`$HOSTNAME`), CPU brand,
  the first `/sys/block/*/serial`, the MAC of the first non-virtual interface, and `/etc/machine-id`.
- What each component does in containers and pods, inferred from the code and not yet tested:
  - **hostname:** stable only in a StatefulSet (`voltrus-0`); a Deployment pod gets a new name each
    time.
  - **MAC:** the pod's `eth0` is not in the virtual-prefix list, so the value is the veth MAC, which
    is new for every pod.
  - **machine-id:** Alpine has no `/etc/machine-id`, so the value is a constant `"unknown"`.
  - **CPU brand and disk serial:** these belong to the node, so they change when the pod moves to
    another node.
- Result: on one node a StatefulSet pod keeps 3 of 5 (hostname, CPU, disk). After a reschedule to
  different hardware it keeps 1 or 2, and the licence is refused (`InvalidFingerprint`) on start
  (`licensing/verification.rs:31, 60-78`).
- The pair licence allows exactly one partner (`licensing/pair.rs`), so more than two nodes cannot
  share a licence. That matches the pair design.

### S7. Smaller items found on the way

- `--watchdog` polls a hard-coded `localhost:8080` (`src/app.rs:31`), although the default port is
  3000, and restarts with `pkill -f voltrus` (`app.rs:53`), which also kills other Voltrus
  processes on the host.
- `deploy.sh`'s health URL never fails (see section 0).
- Driver redundancy: one poller per device, with no secondary IP or redundant device path. That is
  out of scope here. The pair gives server redundancy, not field-network redundancy.

## 2. Work, in order

### Layer 0: Core (public repo, PR to `VoltrusID/voltrus-scada`)

| # | Change | Test |
|---|---|---|
| 0.1 | `GET /api/v1/health/live` (process answers, no DB) and `GET /api/v1/health/ready`. Ready means: storage answers `SELECT 1` within 2 s, schema is current, and the node is not draining. The JSON body also says `active` (node role) and `version`. A `?role=active` query makes `ready` answer 503 on a passive node, so a load balancer can use one probe for writes. Both endpoints need no sign-in. Every response carries `X-Voltrus-Version`, so the probe can record which version served it. `/api/v1/health` is unchanged. | Unit tests on the handlers: draining → 503, passive + `role=active` → 503, DB timeout → 503. |
| 0.2 | **Drain on SIGTERM.** Mark draining, so `ready` answers 503. Keep serving for `shutdown_delay_ms` (config and `VOLTRUS_SHUTDOWN_DELAY_MS`; default 0 for bare metal, 5000 in the chart) while the Service drops the endpoint. Then run the existing flush and drain. Close WebSockets with code **1012 (service restart)**. The client reconnects at once on 1012 instead of backing off, and keeps showing its last values meanwhile, as it already does. | Shutdown sequence test with a real listener: ready flips before the listener closes; WS gets 1012. Client unit test for the 1012 path. |
| 0.3 | **Tracked migrations.** New table `schema_migrations(name PRIMARY KEY, applied_at, binary_version)` and `schema_versions(binary_version PRIMARY KEY, first_opened_at, last_opened_at)`. The current block becomes one step, `0000_legacy_idempotent`, which still runs on every open: it is idempotent, and it is what existing databases rely on. New migrations go into an ordered list. Each runs once, in a transaction together with its ledger row. Errors are reported instead of swallowed. `voltrus migrate status` lists applied and pending steps and the versions that have opened the database. When a newer binary has opened the database, start-up warns and `ready` reports `schema: newer` (a downgrade). | Fresh DB, existing DB from the previous release (fixture), re-run (no-op), a failing step rolls back its ledger row, downgrade detection. |
| 0.4 | **Historian store-and-forward.** When `insert_batch` fails, keep the batch in a bounded in-memory queue (`history_buffer_max_rows`, default 100,000) and retry it before the next pass, oldest first. Overflow drops the oldest rows, counted, and logged once per minute. The queue depth and drop count appear in `/metrics` and `/api/v1/health/ready`. The final persistence pass at shutdown writes the queue too. | Unit test with a storage that fails N times then recovers: no sample lost under the cap, the oldest dropped over it. |
| 0.5 | Gate design-history maintenance on `node_role::is_active()`. | Unit: the passive node does no maintenance. |
| 0.6 | `deploy/voltrus.service`: `TimeoutStopSec=20`. `--watchdog`: poll the configured port, and restart only its own child process. | Small, reviewed by reading. |
| 0.7 | Image: `deploy/docker/entrypoint.sh` gains `VOLTRUS_CONFIG_TEMPLATE` (render the config from env on every start, for the pair: `VOLTRUS_HA_NODE_ID`, `..._ROLE`, `..._PEER`). CI publishes `ghcr.io/voltrusid/scada:<version>` on release, multi-arch, with OCI labels for version and git SHA. Publishing happens only on a pushed version tag. | CI's docker smoke test extended to `/health/ready`. |

### Layer 1: compose bundle and offline bundle (Core repo, `deploy/compose/`, `deploy/bundle/`)

- `deploy/compose/compose.yaml`: single node, using the image's `/data` volume and probes.
- `deploy/compose/compose.pair.yaml`: Enterprise pair, with two nodes, a witness, and Caddy routing
  to the node whose `/api/v1/health/ready?role=active` answers.
- `deploy/bundle/bundle.sh` (connected side) writes:
  - `crane pull --format oci` of the images, so layer media types are kept (lesson from the lab);
  - the chart `.tgz`, the compose files and `install.sh` / `upgrade.sh`;
  - `SHA256SUMS`.
- `install.sh` (site side): verify checksums, push into the site registry (or `docker load` for a
  single host), and start.

### Layer 2: Helm chart (Core repo, `deploy/helm/voltrus-scada/`)

- **`mode: single`** (default, Core image): a StatefulSet with one replica and one PVC.
  - `updateStrategy` must replace the pod (one SQLite writer), so a single-node upgrade has a
    restart window.
  - The chart README states that outage plainly, with the measured number.
- **`mode: pair`** (needs the Enterprise image): a StatefulSet with two replicas.
  - `voltrus-0` starts as primary and `voltrus-1` as standby. Each pod has its own PVC.
  - Peers find each other through a headless Service (`voltrus-1.voltrus-ha:7901`).
  - The witness is a one-replica Deployment (`--ha-witness`).
  - Pod anti-affinity is required. A PDB sets `maxUnavailable: 1`.
- `updateStrategy: OnDelete`. The upgrade is ordered by `scripts/upgrade-pair.sh`, and by an Argo CD
  PreSync/Sync hook Job for GitOps:
  1. upgrade the standby, and wait until it is `streaming`;
  2. switch over (`force-failover`) and wait until the other node is active;
  3. upgrade the old primary, and wait until it is `streaming` again.

  This is the lab's "backup site first, hand over, then main" sequence, done with the pair's own
  switchover.
- Services:
  - `voltrus` routes operators to the active node only. Its selector is the pod label
    `voltrus.io/role=active`, which a small Enterprise change keeps current (see E2). Without that
    label, use the `?role=active` readiness on a separate port.
  - `voltrus-view` routes wallboards and read-only screens to every ready pod. It needs
    `ha.standby_polling: true` so the standby has live values. **Trade-off:** the devices are
    polled twice, which some PLCs refuse.
- Restricted Pod Security (non-root, read-only root FS, no capabilities, seccomp), resource
  requests, and probes from 0.1.
- `values-lab.yaml`, an Argo CD `Application` example under `deploy/gitops/`, and a "New to
  Kubernetes?" section in the chart README, as in the lab.

### Enterprise (repo `voltrus-scada-enterprise`)

| # | Change |
|---|---|
| E1 | `deploy/deploy.sh`: check `/api/v1/health/ready` (real JSON, not the SPA), keep the previous `/opt/voltrus` as `/opt/voltrus.prev`, and roll back when the new one is not ready within 60 s. For a pair: upgrade the standby first, switch over, then the other node (same order as the chart). |
| E2 | Optional `ha.kubernetes.label_pods: true`: on every role change, the node patches its own pod label `voltrus.io/role` through the in-cluster API (service account token, RBAC `patch pods` in its namespace only). Patroni uses the same pattern. Off by default, so non-Kubernetes installs are unchanged. |
| E3 | On demotion (switchover or fencing), close WebSockets with 1012. Browsers then reconnect through the `voltrus` Service to the new active node, instead of staying on a read-only standby. |
| E4 | Bump the `core` submodule to the Core commit with layer 0. |

### Licence for containers (S6)

Decided 2026-12-07: option B, built in Enterprise (`docs/enterprise/licensing.md` there). The
options as they were weighed:

| Option | How it binds | Survives a pod reschedule | Offline | Copy risk | Effort |
|---|---|---|---|---|---|
| **A. Document only** | StatefulSet with stable hostname; same node | Same node only; another node → refused | Yes | as today | none |
| **B. Installation-bound** | Random installation id in the DB; licence signed for it (`binding: installation`) | Yes | Yes | Copying the whole DB copies the licence (mitigated by term licences) | medium, plus the activation worker and the offline signer |
| **C. Cluster-bound** | `kube-system` namespace UID (or the Docker host's machine-id for compose) | Yes, until the cluster is rebuilt | Yes | Low | medium; a cluster rebuild or DR restore needs reactivation |
| D. Floating / online | licence server leases | Yes | **No** | lowest | rejected: breaks air-gapped plants |

Recommendation: **B, limited to the pair** (one installation id per pair, which the pair licence
already shares), plus a reactivation path for DR. **The lab prototype uses none of these.** It runs
the existing `voltrus-ha-test-node` build, which the integration test already uses: the real
add-on with the licence resolved without a signature, never released
(`enterprise/src/bin/ha_test_node.rs`).

## 3. Measurement (lab method)

The cluster is kind `voltrus-lab`: one control plane plus two workers labelled `voltrus/site=a|b`.
The local registry is `voltrus-lab-registry`. Everything is labelled `voltrus-lab`. The `ccl`
cluster is never touched. Both are removed at the end.

- **Workload:** `simulate_devices: true` (in-process Modbus simulator, `src/app.rs:292-295`), so
  live values change every poll without external simulators.
- **Probe:** `scripts/lab/upgrade_probe.py`, a port of the lab's `tools/upgrade_probe.py`.
  - It calls the read path the operator view uses, through the Service, every 0.25 s, with a
    signed-in token.
  - It records whether the request answered, the age of the newest live value (server timestamp
    vs now), `X-Voltrus-Version` and the node role.
  - The summary reports: probes, failed requests, longest unavailable window, maximum data age,
    and versions seen.
- **Runs**, each recorded in `docs/benchmarks/upgrade-availability.csv` (date, run, metric, value,
  unit, note), with the raw probes in `docs/benchmarks/upgrade-runs/<run>.jsonl.gz`; failed runs are
  kept and labelled:
  1. **before:** `mode: single`, released v0.55.2 → candidate, a plain chart upgrade;
  2. **after (single):** the same with layer 0 (readiness + drain), to show what a single node can
     and cannot do;
  3. **after (pair):** `mode: pair`, ordered upgrade with switchover;
  4. **failover:** freeze the active node's kind worker (`docker pause`, the lab's frozen-node
     test), and measure time to fresh data on `voltrus` and `voltrus-view`.
- No number goes into a doc unless it comes from these files.

## 4. Out of scope

- Field redundancy (dual network paths to PLCs, redundant RTUs).
- More than two active-capable nodes. The pair design is two nodes; N-replica SCADA would need a
  shared historian, which is a different product decision.
- Postgres/TimescaleDB historian backend.
