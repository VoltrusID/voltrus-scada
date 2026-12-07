# Infrastructure lab (kind)

These scripts reproduce [docs/benchmarks/upgrade-availability.md](../../docs/benchmarks/upgrade-availability.md)
on one Linux machine with Docker, kind, kubectl, helm and crane, without root.

- Everything the lab creates is named or labelled `voltrus-lab`: the cluster, the registry container
  and its volume, the network, and the images.
- Every command passes `--context kind-voltrus-lab`.
- `kind create cluster` switches your kubeconfig's current context to the new cluster, so switch it
  back if other work relies on it.

| Script | What it does |
|---|---|
| `up.sh` | Starts the registry `voltrus-lab-registry` (localhost:5011) and creates the kind cluster `voltrus-lab`, which pulls every upstream registry through it. |
| `image.sh <binary> <repo:tag>` | Packages a Linux musl binary as the Voltrus image (Dockerfile target `prebuilt`) and pushes it to the lab registry. |
| `modbus-sim.yaml` | The field device: Voltrus' Modbus simulator (default PM5560 power meter) at 10.96.200.20:5020. |
| `values/*.yaml` | The runs: `single-before`, `single-after`, `pair-before`, `pair-after`, `hook`, `airgap`, plus the devices (`devices.yaml` simulated, `devices-sim.yaml` on the Modbus simulator). |
| `reinstall.sh <values>...` | Fresh install (data deleted), then `bootstrap-admin.sh`. |
| `bootstrap-admin.sh <pod>` | Takes over the generated admin account and creates a read-only API key for the probe. |
| `upgrade_probe.py` | The 0.25 s probe (`run` / `summary`). |
| `measure.sh <label> <url> <command>` | Runs a change under the probe and writes `docs/benchmarks/upgrade-availability.csv`. |
| `freeze.sh [s]` | `docker pause` of the kind node that runs the active node (hung machine), then thaws it. |
| `egress.sh block\|allow\|test` | Simulates an air-gapped site: nodes reach only private addresses. |
| `argocd-up.sh` | Installs Argo CD from an offline bundle (`ARGO_BUNDLE`) through the lab registry. |
| `gitserver.py` | Lab site Git server (smart HTTP around `git http-backend`), run as container `voltrus-lab-git`. |
| `gitops-up.sh` / `gitops-upgrade.sh <id>` | Hands the release to Argo CD (site repo, secrets, Application), and runs a one-commit upgrade. |
| `down.sh` | Removes everything above. |

## The runs, in order

```bash
scripts/lab/up.sh
scripts/lab/image.sh dist/voltrus voltrus/scada:0.55.2      # and the other images in the benchmark doc
kubectl --context kind-voltrus-lab create ns voltrus
kubectl --context kind-voltrus-lab -n voltrus apply -f scripts/lab/modbus-sim.yaml
CH=$PWD/deploy/helm/voltrus-scada S=$PWD/scripts/lab

# single node: before, then after
$S/reinstall.sh $S/values/single-before.yaml $S/values/devices.yaml
$S/measure.sh single-before-r1 http://127.0.0.1:29080 helm --kube-context kind-voltrus-lab upgrade voltrus $CH -n voltrus --reuse-values --set buildId=r1 --wait

# pair: before (Kubernetes rolling update), after (ordered upgrade)
$S/reinstall.sh $S/values/pair-before.yaml $S/values/devices-sim.yaml
$S/measure.sh pair-before-r1 http://127.0.0.1:29080 helm --kube-context kind-voltrus-lab upgrade voltrus $CH -n voltrus --reuse-values --set buildId=r1 --wait
$S/reinstall.sh $S/values/pair-after.yaml $S/values/devices-sim.yaml
export KUBECTL="kubectl --context kind-voltrus-lab" VOLTRUS_ADMIN_PASSWORD=$(cat ~/.cache/voltrus-lab-admin)
$S/measure.sh pair-final-r1 http://127.0.0.1:29080 sh -c "helm --kube-context kind-voltrus-lab upgrade voltrus $CH -n voltrus --reuse-values --set buildId=r1 && sh $CH/upgrade-pair.sh voltrus voltrus"

# failover
$S/measure.sh failover-final-r1 http://127.0.0.1:29080 $S/freeze.sh 40

# GitOps: Argo CD from an offline bundle, site Git server, then a one-commit upgrade
ARGO_BUNDLE=/path/to/argocd-bundle $S/argocd-up.sh
docker build -t voltrus-lab-gitserver:1 -f - $S <<<'FROM alpine:3.21
RUN apk add --no-cache git git-daemon python3
COPY gitserver.py /app/gitserver.py
ENV GIT_PROJECT_ROOT=/srv/git HOME=/tmp
ENTRYPOINT ["python3","/app/gitserver.py","0.0.0.0","8418"]'
docker run -d --name voltrus-lab-git --label voltrus-lab=1 --user $(id -u):$(id -g) --network voltrus-lab-net \
  --ip 172.25.0.250 -p 127.0.0.1:29418:8418 -v ~/.cache/voltrus-lab-git:/srv/git voltrus-lab-gitserver:1
$S/gitops-up.sh
$S/measure.sh gitops-r1 http://127.0.0.1:29080 $S/gitops-upgrade.sh gitops-1

# air-gapped install from the offline bundle
deploy/bundle/bundle.sh /tmp/bundle localhost:5011/voltrus/scada-ent:<tag> localhost:5011/voltrus/kubectl:<tag>
$S/egress.sh block && $S/egress.sh test
KUBE_CONTEXT=kind-voltrus-lab CRANE_INSECURE=1 /tmp/bundle/install.sh localhost:5011/site $S/values/airgap.yaml plant voltrus-airgap
$S/egress.sh allow

scripts/lab/down.sh
```

Pair images are the Enterprise `voltrus-ha-test-node` build:

```bash
cd voltrus-scada-enterprise/enterprise
VOLTRUS_SKIP_UI_EMBED=1 cargo zigbuild --release --target x86_64-unknown-linux-musl \
  --features ha-test-node --bin voltrus-ha-test-node
```

That build is the real add-on with the licence resolved without a signature. It is never released.

## Docker Compose runs

The same probe against `deploy/compose`, without Kubernetes. The project is `voltrus-lab-scada`,
everything carries the label `voltrus-lab=1`, and the host ports are 29180-29184 on 127.0.0.1.

| File | What it does |
|---|---|
| `compose/compose.lab.yaml` | Override for `compose.yaml`: renders `compose/config.single.yaml` (two simulated meters), lab label. |
| `compose/compose.lab.pair.yaml` | Override for `compose.pair.yaml`: lab labels (the env file points the template at `compose/config.pair.yaml`). |
| `compose/upgrade.sh single\|pair <env-file> <build-id> [image]` | One upgrade: sets `VOLTRUS_BUILD_ID` (and the image), then `docker compose up -d --wait` (single) or `deploy/compose/upgrade-pair.sh` (pair). |

```bash
S=$PWD/scripts/lab C=$PWD/deploy/compose
# single node: an env file with VOLTRUS_IMAGE, VOLTRUS_BIND=127.0.0.1, VOLTRUS_HTTP_PORT=29180,
# VOLTRUS_AUTH_SECRET, VOLTRUS_CONFIG_TEMPLATE_FILE=$S/compose/config.single.yaml, VOLTRUS_BUILD_ID=c0
docker compose -p voltrus-lab-scada --env-file single.env -f $C/compose.yaml -f $S/compose/compose.lab.yaml up -d --wait
EXEC="docker exec voltrus-lab-scada-voltrus-1" $S/bootstrap-admin.sh -
PROBE_VIA="the compose node's published port" $S/measure.sh compose-single-r1 http://127.0.0.1:29180 $S/compose/upgrade.sh single single.env c1

# pair (Enterprise ha-test-node image): VOLTRUS_IMAGE, VOLTRUS_BIND=127.0.0.1, VOLTRUS_HTTP_PORT=29181,
# VOLTRUS_VIEW_PORT=29182, VOLTRUS_NODE0_PORT=29183, VOLTRUS_NODE1_PORT=29184, both secrets,
# VOLTRUS_CONFIG_TEMPLATE_FILE=$S/compose/config.pair.yaml, VOLTRUS_BUILD_ID=p0
docker compose -p voltrus-lab-scada --env-file pair.env -f $C/compose.pair.yaml -f $S/compose/compose.lab.pair.yaml up -d --wait
EXEC="docker exec voltrus-lab-scada-voltrus-0-1" $S/bootstrap-admin.sh -
PROBE_VIA="the compose router's operator port" $S/measure.sh compose-pair-r1 http://127.0.0.1:29181 $S/compose/upgrade.sh pair pair.env p1
docker compose -p voltrus-lab-scada down -v
```
