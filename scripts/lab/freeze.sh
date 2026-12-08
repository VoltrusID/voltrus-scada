#!/usr/bin/env bash
# Lab failover test (same method as the grid lab): freeze the kind node that
# runs the active node with `docker pause` (no clean shutdown: its TCP peers
# just go silent), keep it frozen for SECONDS, then thaw it.
# usage: freeze.sh [seconds]
set -euo pipefail
cd "$(dirname "$0")"; source ./lib.sh
SECS=${1:-40}
NODE=$(k -n $NS get pods -l app.kubernetes.io/component=node,voltrus.io/role=active -o jsonpath='{.items[0].spec.nodeName}' 2>/dev/null || true)
if [ -z "$NODE" ]; then  # an install without role labels: ask each pod
  for p in voltrus-0 voltrus-1; do
    if k -n $NS exec $p -- wget -q -O /dev/null -T 3 http://127.0.0.1:3000/api/v1/ha/active 2>/dev/null; then
      NODE=$(k -n $NS get pod $p -o jsonpath='{.spec.nodeName}'); break; fi
  done
fi
echo "$(date +%T) freezing $NODE for ${SECS}s"
docker pause "$NODE" >/dev/null
sleep "$SECS"
docker unpause "$NODE" >/dev/null
echo "$(date +%T) thawed $NODE"
