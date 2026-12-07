#!/bin/sh
# Tests for deploy/docker/entrypoint.sh: pair settings from the pod index and
# config rendering from a template. Run: sh deploy/docker/tests/entrypoint_test.sh
# (CI runs it inside the image's Alpine/BusyBox shell too: see .github/workflows/ci.yml).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
entry="$here/../entrypoint.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: expected [$3], got [$2]"; fail=1; fi; }

# Run the entrypoint with /data and the binary redirected into $work.
run() {
    sed -e "s#/data/config.yaml#$work/config.yaml#g" \
        -e "s#exec /usr/local/bin/voltrus \"\$CONFIG\"#cat \"\$CONFIG\"#" "$entry" > "$work/entry.sh"
    env "$@" sh "$work/entry.sh"
}

cat > "$work/tpl.yaml" <<'T'
ha:
  node_id: "${HA_NODE_ID}"
  role: ${HA_ROLE}
  peer_address: "${HA_PEER_ADDRESS}"
auth_secret: "${VOLTRUS_AUTH_SECRET}"
kept: "${NOT_SET_ANYWHERE}"
T

out=$(run VOLTRUS_CONFIG_TEMPLATE="$work/tpl.yaml" VOLTRUS_HA_POD_INDEX=0 \
    VOLTRUS_HA_PEER_FORMAT="voltrus-{peer}.voltrus-ha:7901" VOLTRUS_AUTH_SECRET=s3cret)
check "index 0 is the primary" "$(echo "$out" | grep 'role:' | tr -d ' ')" "role:primary"
check "index 0 peers with index 1" "$(echo "$out" | grep peer_address | tr -d ' ')" 'peer_address:"voltrus-1.voltrus-ha:7901"'
check "node id from the index" "$(echo "$out" | grep node_id | tr -d ' ')" 'node_id:"node-0"'
check "secret from the environment" "$(echo "$out" | grep auth_secret)" 'auth_secret: "s3cret"'
check "unset variables stay as written" "$(echo "$out" | grep kept)" 'kept: "${NOT_SET_ANYWHERE}"'

out=$(run VOLTRUS_CONFIG_TEMPLATE="$work/tpl.yaml" VOLTRUS_HA_POD_INDEX=1 \
    VOLTRUS_HA_PEER_FORMAT="voltrus-{peer}.voltrus-ha:7901")
check "index 1 is the standby" "$(echo "$out" | grep 'role:' | tr -d ' ')" "role:standby"
check "index 1 peers with index 0" "$(echo "$out" | grep peer_address | tr -d ' ')" 'peer_address:"voltrus-0.voltrus-ha:7901"'

printf 'peer_pod: "${HA_PEER_POD}"\n' > "$work/tpl2.yaml"
out=$(run VOLTRUS_CONFIG_TEMPLATE="$work/tpl2.yaml" VOLTRUS_HA_POD_INDEX=1 POD_NAME=scada-1)
check "the partner's pod name" "$(echo "$out" | grep peer_pod)" 'peer_pod: "scada-0"'

if run VOLTRUS_CONFIG_TEMPLATE="$work/tpl.yaml" VOLTRUS_HA_POD_INDEX=2 >/dev/null 2>&1; then
    check "a third node is refused" "started" "refused"
else
    check "a third node is refused" "refused" "refused"
fi

exit $fail
