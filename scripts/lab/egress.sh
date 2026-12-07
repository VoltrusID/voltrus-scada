#!/usr/bin/env bash
# Simulate an air-gapped site: the kind nodes (and their pods) may only reach
# private addresses. `egress.sh block|allow|test`. Same method as the grid lab.
set -uo pipefail
cd "$(dirname "$0")"; source ./lib.sh
NODES=$(kind get nodes --name $CLUSTER)
case ${1:-test} in
  block)
    for n in $NODES; do docker exec -i "$n" sh -s <<'SH'
iptables -N VOLTRUS-LAB-EGRESS 2>/dev/null || iptables -F VOLTRUS-LAB-EGRESS
for net in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 127.0.0.0/8; do iptables -A VOLTRUS-LAB-EGRESS -d $net -j RETURN; done
iptables -A VOLTRUS-LAB-EGRESS -j REJECT
iptables -C OUTPUT -j VOLTRUS-LAB-EGRESS 2>/dev/null || iptables -I OUTPUT 1 -j VOLTRUS-LAB-EGRESS
iptables -C FORWARD -j VOLTRUS-LAB-EGRESS 2>/dev/null || iptables -I FORWARD 1 -j VOLTRUS-LAB-EGRESS
SH
    done; echo "egress BLOCKED on: $(echo $NODES)" ;;
  allow)
    for n in $NODES; do docker exec "$n" sh -c 'iptables -D OUTPUT -j VOLTRUS-LAB-EGRESS 2>/dev/null; iptables -D FORWARD -j VOLTRUS-LAB-EGRESS 2>/dev/null; iptables -F VOLTRUS-LAB-EGRESS 2>/dev/null; iptables -X VOLTRUS-LAB-EGRESS 2>/dev/null; true'; done
    echo "egress allowed" ;;
  test)
    n=$(echo "$NODES" | head -1)
    printf '# %s: HTTPS to the internet -> ' "$n"
    docker exec "$n" timeout 8 curl -sS -o /dev/null -w '%{http_code}\n' https://ghcr.io 2>&1 | tail -1
    printf '# %s: pull with no site mirror (gcr.io) -> ' "$n"
    docker exec "$n" timeout 20 crictl pull gcr.io/google-containers/pause:3.2 >/dev/null 2>&1 && echo "pulled (NOT air-gapped)" || echo "refused"
    true ;;
esac
