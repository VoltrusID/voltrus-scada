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
