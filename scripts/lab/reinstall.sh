#!/usr/bin/env bash
# Lab: remove the voltrus release with its data and install it fresh with the
# given values files, then take over the admin account and wait for the pair
# (if any) to stream. usage: reinstall.sh <values.yaml>...
set -euo pipefail
args=(); for f in "$@"; do args+=(-f "$(realpath "$f")"); done
cd "$(dirname "$0")"; source ./lib.sh
CH=$(cd ../../deploy/helm/voltrus-scada && pwd)
helm --kube-context $KCTX uninstall voltrus -n $NS >/dev/null 2>&1 || true
k -n $NS delete pvc -l app.kubernetes.io/instance=voltrus --wait=true >/dev/null 2>&1 || true
k -n $NS delete pvc data-voltrus-0 data-voltrus-1 --ignore-not-found --wait=true >/dev/null
k -n $NS delete secret voltrus-secrets --ignore-not-found >/dev/null
k -n $NS wait --for=delete pod/voltrus-0 pod/voltrus-1 --timeout=120s >/dev/null 2>&1 || true
rm -f "$HOME/.cache/voltrus-lab-key"
helm --kube-context $KCTX upgrade --install voltrus "$CH" -n $NS --create-namespace "${args[@]}" --wait --timeout 5m | grep STATUS
# helm --wait does not wait for an OnDelete StatefulSet (mode: pair)
k -n $NS wait --for=condition=Ready pod -l app.kubernetes.io/component=node --timeout=180s >/dev/null
./bootstrap-admin.sh voltrus-0
if k -n $NS get pod voltrus-1 >/dev/null 2>&1; then
  for i in $(seq 1 60); do
    k -n $NS logs voltrus-1 2>/dev/null | grep -q "full sync complete\|streaming" && { echo "pair streaming"; break; }
    sleep 1
  done
fi
