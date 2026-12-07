# Voltrus SCADA Helm chart

This chart installs Voltrus SCADA on Kubernetes in one of two modes:

- **`mode: single`** runs one node with the Core image.
- **`mode: pair`** runs a hot standby pair with the Enterprise image.

Upgrades of a pair keep the operator view up. The measurements are in
[docs/benchmarks/upgrade-availability.md](../../../docs/benchmarks/upgrade-availability.md).

## New to Kubernetes? The ideas in two minutes

- **Docker** runs containers on one machine. **Kubernetes** runs them across several machines. You
  declare what you want, for example "two Voltrus nodes, never on the same machine". Kubernetes places
  them, restarts them when they die, and replaces them during an upgrade.
- **Helm** is a package manager for running applications on a cluster. A **chart** (this directory)
  is the package: YAML templates with blanks, plus `values.yaml` to fill them. A plant keeps a small
  values file of its own and changes only that.
- **GitOps** means an agent inside the cluster (Argo CD) watches a Git repository and keeps changing the
  cluster until it matches. An upgrade is a one-line commit, such as a new image tag, and a rollback
  is a revert.
  - On an air-gapped site, the Git server and the image registry are inside the site. They are
    filled from an offline bundle ([deploy/bundle](../../bundle)).
- **The objects this chart creates**, and why each exists:

| Object | Why |
|---|---|
| StatefulSet `voltrus` | Gives each node a stable name (`voltrus-0`, `voltrus-1`) and its own disk (PVC). The node's SQLite database lives on that disk. |
| Service `voltrus` | The address operators use. In a pair it reaches only the **active** node: each node labels its own pod `voltrus.io/role=active` or `standby`. |
| Service `voltrus-view` | Pair only. Reaches every ready node, for wallboards and read-only screens. The standby polls the devices too (`pair.standbyPolling`). |
| Service `voltrus-ha` | Stable DNS names for the pair link, `voltrus-1.voltrus-ha:7901`. |
| Deployment `voltrus-witness` | The arbiter: a lease that stops a network split from ever giving you two active nodes. Put it on a third machine. |
| PodDisruptionBudget | A node drain takes at most one node of the pair at a time. |
| Job `voltrus-upgrade` | Optional (`pair.upgradeHook`). Runs the ordered upgrade after every `helm upgrade` or Argo CD sync. |

## Install

Single node:

```bash
helm upgrade --install voltrus deploy/helm/voltrus-scada -n voltrus --create-namespace \
  --set image.tag=0.56.0
kubectl -n voltrus exec voltrus-0 -- cat /data/initial-admin-password   # first sign-in
```

Hot standby pair (Enterprise image; its licence is shared over the pair link):

```bash
helm upgrade --install voltrus deploy/helm/voltrus-scada -n voltrus --create-namespace \
  --set mode=pair --set image.repository=<registry>/voltrus/scada-enterprise --set image.tag=0.56.1
```

Two choices to make before going to production:

- **Licence in pods.** By default the Enterprise licence is bound to machine properties: hostname, MAC,
  CPU, disk serial and machine-id, with 3 of 5 needing to match. In a pod, the hostname stays stable (it
  is the StatefulSet pod name), but the MAC changes with every pod. CPU and disk serial change when the
  pod moves to another machine. Keep each node on its machine (`nodeSelector`), or ask for an
  installation-bound licence, which is bound to an id kept in the database instead (Enterprise
  `docs/enterprise/licensing.md`).
- **Secrets.** Without `auth.existingSecret`, Helm generates the session and pair secrets once and keeps
  them. Argo CD renders charts without cluster access, so with GitOps you must create the Secret
  yourself (see [deploy/gitops](../../gitops/application.yaml)).

## Upgrade

**Single node.** `helm upgrade` replaces the pod. Expect a short outage: 3–5 s measured in the lab.
Browsers keep the last values on screen and reconnect.

**Pair.** The StatefulSet uses `updateStrategy: OnDelete`, so `helm upgrade` changes no pod by itself.
Then run:

```bash
VOLTRUS_ADMIN_PASSWORD=... deploy/helm/voltrus-scada/upgrade-pair.sh voltrus voltrus
```

The script:

1. Restarts the standby on the new version and waits until it streams again.
2. Switches over (`POST /api/v1/ha/force-failover`, about 0.3 s): the upgraded node becomes active.
3. Restarts the old primary, which comes back as the standby.

With `pair.upgradeHook.enabled: true`, a Job runs the same script after every upgrade or Argo CD sync.
A commit is then the whole upgrade.

Migrations must be expand-only within a release (add tables, columns and indexes; never drop or rename
in the same release). During step 1 the new standby applies changes that the old primary sends.

## Health

| Path | Use |
|---|---|
| `/api/v1/health/live` | Liveness. The process answers; the database is not checked. |
| `/api/v1/health/ready` | Readiness. Answers 503 while draining or when the database does not answer within 2 s. With `?role=active` it also answers 503 on a standby. |
| `/api/v1/ha/active` | 200 on the active node of a pair (no sign-in). |

On SIGTERM the node marks itself not ready, then keeps serving for `config.shutdownDelayMs` (5 s by
default) while the Service drops it. After that it asks browsers to reconnect (WebSocket close 1012),
writes its last samples and exits.
