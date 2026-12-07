#!/usr/bin/env bash
# Lab GitOps upgrade: change ONE value in the site repo, commit, push. Argo CD
# polls (30 s), syncs, and its PostSync hook runs the ordered pair upgrade.
# Waits until both nodes run the new revision and the hook Job succeeded.
# usage: gitops-upgrade.sh <key=value for yq-less sed: buildId value>
set -euo pipefail
cd "$(dirname "$0")"; source ./lib.sh
BUILD=${1:?usage: gitops-upgrade.sh <buildId>}
WORK=$HOME/.cache/voltrus-lab-site
if grep -q '^buildId:' "$WORK/site/values.yaml"; then
  sed -i "s/^buildId:.*/buildId: $BUILD/" "$WORK/site/values.yaml"
else
  echo "buildId: $BUILD" >> "$WORK/site/values.yaml"
fi
git -C "$WORK" -c user.name=site-engineer -c user.email=site@lab.invalid commit -qam "site: upgrade ($BUILD)"
git -C "$WORK" push -q origin main
t0=$(date +%s)
echo "$(date +%T) pushed $(git -C "$WORK" log --oneline -1)"
want() { k -n $NS get statefulset voltrus -o jsonpath='{.spec.template.spec.containers[0].env}' | grep -q "\"$BUILD\""; }
until want; do sleep 2; done
echo "$(date +%T) Argo CD synced the StatefulSet ($(( $(date +%s) - t0 )) s after the push)"
rev() { k -n $NS get statefulset voltrus -o jsonpath='{.status.updateRevision}'; }
done_() {
  [ "$(k -n $NS get pod voltrus-0 -o jsonpath='{.metadata.labels.controller-revision-hash}')" = "$(rev)" ] &&
  [ "$(k -n $NS get pod voltrus-1 -o jsonpath='{.metadata.labels.controller-revision-hash}')" = "$(rev)" ] &&
  [ "$(k -n $NS get job voltrus-upgrade -o jsonpath='{.status.succeeded}' 2>/dev/null)" = 1 ]
}
until done_; do sleep 2; done
echo "$(date +%T) both nodes on $(rev), hook Job succeeded ($(( $(date +%s) - t0 )) s after the push)"
