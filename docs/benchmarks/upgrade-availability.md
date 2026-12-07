# Upgrade and failover availability (lab)

Measured on 2026-12-07 on one Linux laptop with a kind cluster, `voltrus-lab` (the Docker Compose
runs, 2026-12-07/08, have [their own section](#docker-compose-no-kubernetes)). The cluster has one
control plane and two workers, and the two workers play the two machines of a pair. Every number below
comes from [`upgrade-availability.csv`](upgrade-availability.csv), and the raw probes are in
[`upgrade-runs/`](upgrade-runs/), with two exceptions that the CSV does not keep: the switchover
durations (`duration_ms` in the `force-failover` answer that `upgrade-pair.sh` prints) and the Argo CD
sync times (printed by `gitops-upgrade.sh`). The scripts are in [`scripts/lab/`](../../scripts/lab/README.md).
These are lab seconds, on one machine, so read them for the shape of the result.

## Method

This is the method of the grid control-centre infra lab's upgrade probe, ported to Voltrus.

- [`upgrade_probe.py`](../../scripts/lab/upgrade_probe.py) calls the operator address (a NodePort
  Service) every 0.25 s with a 1 s timeout. It sends two requests each time:
  - **Operator view:** `GET /api/v1/live` with an API key, the request the live screens make. It
    records whether the request failed, the age of the newest live value (now minus the newest
    device `ts_ms`), and the version and role that answered.
  - **Control path:** `GET /api/v1/ha/active`, which shows whether a control action sent to the same
    address would reach the node that acts. On a single node this answers 404 and is not counted.
- [`measure.sh`](../../scripts/lab/measure.sh) starts the probe, waits 10 s, runs the change (upgrade
  or freeze), waits 20 s more, then writes the summary.
- **Devices.** Single-node runs use `simulate_devices`, which polls every second. Pair runs poll the
  Voltrus Modbus simulator in the cluster every second, because Enterprise `master`'s Core (v0.54.0)
  has no `simulate_devices`.
- **Upgrade.** Each upgrade is a real pod replacement. A `buildId` change alters the pod spec, which
  `x-voltrus-version` shows as `<version>+<buildId>`. One run is a genuine image change
  (`pair-upgrade-d96e391-a6d8f2f`).
- **Failover.** [`freeze.sh`](../../scripts/lab/freeze.sh) runs `docker pause` on the kind node that
  hosts the active node for 40 s. That simulates a hung machine rather than a clean stop.
- **Licence.** Pair images are the `voltrus-ha-test-node` build. That is the real Enterprise add-on
  with the licence check stubbed; it is used by `tests/ha_pair.rs` and never released. No licensing
  code was changed.

| Image | What it is |
|---|---|
| `scada:0.55.2` | The released Core v0.55.2 binary (GitHub release, SHA256 checked) |
| `scada:rinfra-7ac9657` | Core from this branch (readiness, drain, 1012, ledger, historian buffer) |
| `scada-ent:before-bd1f764` | Enterprise `master` with Core v0.54.0, ha-test-node build |
| `scada-ent:rinfra-d96e391` | Enterprise branch: pod role label, reconnect on demotion |
| `scada-ent:rinfra-a6d8f2f` | Plus: a node that takes over labels its partner standby |

## Results

### Upgrade, single node

The run here is a chart upgrade that replaces the only pod. Each row covers 127–131 probes over
about 35 s.

| Run | Failed requests | Longest outage | Max data age |
|---|---|---|---|
| before (0.55.2, plain `/api/v1/health` probes), 3 runs | 7, 9, 8 | 3.25, 5.26, 4.25 s | ≤ 1.0 s |
| 0.55.2 → this branch (transition) | 7 | 4.01 s | 0.87 s |
| after (this branch, `shutdownDelayMs: 0`), 3 runs | 7, 9, 8 | 3.25, 4.51, 4.25 s | ≤ 1.0 s |
| after, `shutdownDelayMs: 5000` | 6 | 3.75 s | 0.99 s |

**Reading:** one node with one SQLite file cannot be upgraded without an outage, and these changes do
not change that. The new process can only start once the old one has stopped. The chart README says so.

### Upgrade, hot standby pair

| Run | Probes | Failed requests | Longest outage | Reached the active node | Longest without it |
|---|---|---|---|---|---|
| before: Enterprise master, Service over both nodes, Kubernetes rolling update, 3 runs | 150–156 | 3, 2, 1 | 0.75, 0.5, 0.25 s | 54.7, 46.2, 51.6 % | 4.0, 5.75, 3.76 s |
| after: role-labelled Service, ordered upgrade (`upgrade-pair.sh`), d96e391, 3 runs | 216–219 | 1, 1, 1 | 0.25 s | 99.5, 100, 100 % | 0.25, 0, 0 s |
| after, real image change d96e391 → a6d8f2f | 218 | 2 | 0.25 s | 98.6 % | 0.75 s |
| after, a6d8f2f, 3 runs | 216–255 | 1, 1, 1 | 0.25 s | 99.5, 99.6, 100 % | 0.25, 0.25, 0 s |
| after, the same upgrade as a `helm upgrade` post-upgrade hook Job | 255 | 1 | 0.25 s | 99.6 % | 0.25 s |
| after, **GitOps**: one commit in the site Git, Argo CD sync and PostSync hook, 2 runs | 390, 335 | 1, 1 | 0.25 s | 100, 100 % | 0, 0 s |
| after, probing `voltrus-view` (every ready node) instead | 221 | **0** | 0 s | n/a (both nodes) | n/a |

The controlled switchover reported 319–357 ms in every run (`duration_ms`).

From the push to both nodes upgraded:

| GitOps run | Argo CD synced | Both nodes upgraded |
|---|---|---|
| 1 | 31 s | 68.8 s |
| 2 | 20 s | 54.5 s |

Argo CD polls the site Git every 30 s.

**Reading:**

- **Before:** the operator view rarely failed, because the standby polls too and serves reads. But
  about half of all requests landed on the read-only standby, so control actions would have been
  refused there. For 3.8–5.8 s no request reached an active node: Kubernetes stopped the primary with
  no hand-over, and the standby waited for missed heartbeats.
- **After:** operators reach the active node, apart from at most one probe (0.25 s) per run. The
  exception is the run with the real image change: there 3 probes in a row (0.75 s) reached the
  standby.
- **The one failed probe** in each "after" run is a 1 s timeout right after the switchover, when the
  Service's endpoint moves from one pod to the other. The same upgrade probed through `voltrus-view`,
  whose endpoints do not change, had 0 failures in 221 probes. So I attribute that probe to the
  endpoint switch in kube-proxy, not to Voltrus. That is an inference; I did not trace the packets.
  The run with the real image change has a second failed probe, about 20 s after the switchover and
  right after the 3 probes that reached the standby. Its cause was not investigated.

### Failover: active node frozen for 40 s

| Run | Probes | Failed requests | Longest outage | Reached the active node | Longest without it | Stalest answer |
|---|---|---|---|---|---|---|
| before (Enterprise master, Service over both nodes), 2 runs | 160, 170 | 17, 18 | 3.26, 8.62 s | 45.6, 51.2 % | 6.28, 11.64 s | 0.99, **40.83 s** |
| after d96e391 (role label, but no fencing of the label) | 154 | 18 | 6.27 s | 87 % | 4.26 s | 0.93 s |
| after a6d8f2f (the node taking over labels the frozen partner standby), 2 runs | 258, 258 | 4, 4 | 6.27, 6.28 s | 98.8, 98.8 % | 4.26, 4.28 s | 0.99, 0.83 s |

**Reading:**

- **The takeover itself is the same in every version:** 3 s of heartbeat silence
  (`heartbeat_interval_ms` 1000 × `failover_after_missed` 3), then the witness lease, then promotion.
  In the "after" runs, the 4.3 s without an active node is that window, and it is a setting. The
  "before" runs show longer gaps (6.28 and 11.64 s), because requests also went to the frozen node.
- **What changed is where requests go afterwards.**
  - With the Service over both nodes, half the requests went to the frozen node and timed out for the
    whole 40 s.
  - With only the role label, the frozen node kept its `active` label because it could not remove it.
    The Service then had two endpoints, and timeouts went on for the whole freeze (the last one 38.6 s
    in). Kubernetes had not yet declared the node dead.
  - Since a6d8f2f the node that takes over relabels its partner. The failures stop after the takeover:
    4 timeouts in each run, all within 6.3 s of the first one.
- **A real finding from the "before" run:** when the frozen node thawed, it answered one request with
  live data 40.83 s old before it noticed it had lost the active role. With the label fencing, the
  Service no longer routes to it.

## Docker Compose (no Kubernetes)

Measured on 2026-12-07 (single node) and 2026-12-08 (pair) on the same laptop, with plain Docker and
the files in [`deploy/compose`](../../deploy/compose/README.md), project `voltrus-lab-scada`
([lab steps](../../scripts/lab/README.md#docker-compose-runs)). Same probe and `measure.sh`; it
calls the published port of the node (single) or the router's operator port (pair). Devices are two
`simulate_devices` meters polled every second. As in the kind runs, each upgrade changes
`VOLTRUS_BUILD_ID`, so compose replaces the containers on the same image; no run changes the binary.

| Image | What it is |
|---|---|
| `voltrus-lab-scada-core:a8dad2a` | Core from this branch at a8dad2a (reports 0.55.2), Dockerfile target `prebuilt` |
| `voltrus-lab-scada-ent:b1a7dbc` | Enterprise b1a7dbc with Core a8dad2a (reports 0.56.1), `voltrus-ha-test-node` build |

| Run | Probes | Failed requests | Longest outage | Max data age | Reached the active node | Longest without it |
|---|---|---|---|---|---|---|
| single node, `compose.yaml`, `docker compose up -d --wait`, `VOLTRUS_SHUTDOWN_DELAY_MS=0`, 3 runs | 139, 141, 143 | 8, 5, 11 | 2.07, 1.25, 2.85 s | ≤ 1.0 s | n/a | n/a |
| pair, `compose.pair.yaml` (two nodes, witness, Caddy router), ordered `upgrade-pair.sh`, 3 runs | 161, 160, 162 | **0, 0, 0** | 0 s | ≤ 1.0 s | 98.8, 100, 98.8 % | 0.5, 0, 0.5 s |

The switchover reported 318, 319 and 319 ms (`duration_ms`); the whole ordered upgrade took 10.2–10.5 s.

**Reading:**

- **Single node:** the same outage as in Kubernetes, a little shorter (1.3–2.9 s against 3.3–4.5 s):
  the old container stops, then the new one opens the database. Compose has no Service endpoint to
  update, so the outage is the restart alone.
- **Pair:** no request failed. Two probes in runs 1 and 3 (0.5 s) were answered by the node that had
  just handed over, as standby: Caddy checks `/api/v1/health/ready?role=active` once a second, so for
  up to a second after the switchover it still sends requests to the former active node. Reads are
  served there; a control action in that second would be refused as read-only. In run 2 the probe did
  not hit that second.
- These are one-host runs: the two nodes, the witness and the router share a machine. The two-host
  files (`compose.node.yaml`, `compose.witness.yaml`) were checked with `docker compose config`, not
  run on separate machines.

## What these numbers do not cover

- **Browsers on the WebSocket feed** are not probed. The 1012 reconnect behaviour is covered by unit
  and client tests (`lifecycle`, `serviceRestart.test.ts`), not measured here.
- **One laptop.** The two "machines" share a kernel, a disk and a CPU. Network and disk latencies of a
  real pair differ.
- **Witness placement.** The witness runs on the control-plane node. During setup I first had it on
  the same node as the active pod, and freezing that node would also have frozen the witness. The
  chart now keeps the witness off both nodes' machines (required anti-affinity).
