#!/usr/bin/env bash
# Lab: hand the voltrus release over to Argo CD. Creates the site Git repo
# (chart + site values) on the lab Git server (gitserver.py), the secrets the
# chart cannot generate under Argo CD, and the Application; removes the Helm
# release and its data first. Argo CD must be installed (see README).
set -euo pipefail
cd "$(dirname "$0")"; source ./lib.sh
# The lab Git server container (voltrus-lab-git): Argo CD reaches it at its
# address on the kind network, the host pushes through a published port.
GIT_URL=${GIT_URL:-http://172.25.0.250:8418}
GIT_PUSH=${GIT_PUSH:-http://127.0.0.1:29418}
ROOT=$(cd ../.. && pwd)
WORK=$HOME/.cache/voltrus-lab-site
helm --kube-context $KCTX uninstall voltrus -n $NS >/dev/null 2>&1 || true
k -n $NS delete pvc data-voltrus-0 data-voltrus-1 --ignore-not-found --wait=true >/dev/null
k -n $NS delete secret voltrus-secrets voltrus-admin --ignore-not-found >/dev/null
rm -f "$HOME/.cache/voltrus-lab-key"

# The site's Git repository: the chart as shipped, plus the site's values.
rm -rf "$WORK" && mkdir -p "$WORK/chart" "$WORK/site"
cp -r "$ROOT/deploy/helm/voltrus-scada" "$WORK/chart/"
cat values/pair-after.yaml values/devices-sim.yaml > /dev/null
python3 - "$WORK/site/values.yaml" values/pair-after.yaml values/devices-sim.yaml values/hook.yaml <<'PY'
import sys, yaml
out, *files = sys.argv[1:]
def merge(a, b):
    for k, v in b.items():
        a[k] = merge(a.get(k, {}), v) if isinstance(v, dict) and isinstance(a.get(k), dict) else v
    return a
values = {}
for f in files:
    values = merge(values, yaml.safe_load(open(f)) or {})
values.setdefault("auth", {})["existingSecret"] = "voltrus-secrets"
open(out, "w").write("# Site values (lab). Edit, commit, push: Argo CD applies it.\n" + yaml.safe_dump(values, sort_keys=False))
PY
git -C "$WORK" init -q -b main && git -C "$WORK" add -A && git -C "$WORK" -c user.name=site-engineer -c user.email=site@lab.invalid commit -qm "site: Voltrus SCADA pair"
rm -rf "$HOME/.cache/voltrus-lab-git/voltrus-site.git"
git clone -q --bare "$WORK" "$HOME/.cache/voltrus-lab-git/voltrus-site.git"
git -C "$HOME/.cache/voltrus-lab-git/voltrus-site.git" config http.receivepack true
git -C "$WORK" remote add origin "$GIT_PUSH/voltrus-site.git"

k create namespace $NS --dry-run=client -o yaml | k apply -f - >/dev/null
[ -f "$HOME/.cache/voltrus-lab-admin" ] || head -c 24 /dev/urandom | base64 | tr -d '/+=' | cut -c1-20 | sed 's/$/-Lab1/' > "$HOME/.cache/voltrus-lab-admin"
k -n $NS create secret generic voltrus-secrets --from-literal=auth-secret="$(openssl rand -hex 32)" --from-literal=ha-secret="$(openssl rand -hex 32)" >/dev/null
k -n $NS create secret generic voltrus-admin --from-literal=password="$(cat "$HOME/.cache/voltrus-lab-admin")" >/dev/null
sed "s#http://git.site.local/voltrus-site.git#$GIT_URL/voltrus-site.git#" "$ROOT/deploy/gitops/application.yaml" | k apply -f - >/dev/null
echo "Application created; waiting for the pair"
for i in $(seq 1 180); do
  k -n $NS get pod voltrus-0 voltrus-1 >/dev/null 2>&1 && break; sleep 2
done
k -n $NS wait --for=condition=Ready pod -l app.kubernetes.io/component=node --timeout=300s >/dev/null
./bootstrap-admin.sh voltrus-0
k -n argocd get application voltrus-scada -o jsonpath='{.status.sync.status}/{.status.health.status}{"\n"}'
