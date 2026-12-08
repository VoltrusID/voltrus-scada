#!/bin/sh
# Start Voltrus with /data/config.yaml.
#
# * Default: create it on first start from the image's default with a random
#   auth_secret, so sessions survive restarts; after that the copy in /data is
#   the operator's to edit.
# * VOLTRUS_CONFIG_TEMPLATE=<file> (Helm chart, compose pair): render the
#   config from that template on EVERY start, replacing ${NAME} with the
#   environment variable NAME when it is set (names: capitals, digits, _). The
#   template is the source of truth, so a GitOps change of it takes effect at
#   the next restart.
# * VOLTRUS_HA_POD_INDEX=<n> (StatefulSet pod index, 0 or 1): derive the hot
#   standby settings of a two-node pair: HA_NODE_ID=node-<n>, HA_ROLE=primary
#   for 0 and standby for 1, HA_PEER_INDEX=<the other index>, and
#   HA_PEER_ADDRESS from VOLTRUS_HA_PEER_FORMAT with {peer} replaced by it,
#   and HA_PEER_POD (the partner's pod name, POD_NAME with the other index).
#   The roles are only where a fresh pair starts: afterwards each node keeps
#   its role in its database (docs/enterprise/hot-standby.md).
#
# Any arguments replace the default command (e.g. `voltrus project validate`).
set -eu

if [ "$#" -gt 0 ]; then
    exec "$@"
fi

CONFIG=/data/config.yaml

if [ -n "${VOLTRUS_HA_POD_INDEX:-}" ]; then
    case "$VOLTRUS_HA_POD_INDEX" in
        0) HA_ROLE=primary; HA_PEER_INDEX=1 ;;
        1) HA_ROLE=standby; HA_PEER_INDEX=0 ;;
        *) echo "voltrus: VOLTRUS_HA_POD_INDEX must be 0 or 1 (a pair has two nodes), got $VOLTRUS_HA_POD_INDEX" >&2; exit 64 ;;
    esac
    HA_NODE_ID="node-$VOLTRUS_HA_POD_INDEX"
    HA_PEER_ADDRESS=$(printf '%s' "${VOLTRUS_HA_PEER_FORMAT:-}" | sed "s/{peer}/$HA_PEER_INDEX/g")
    # The partner's pod name (voltrus-0 <-> voltrus-1): a node that takes over
    # also labels it standby, in case it is frozen and cannot do it itself.
    HA_PEER_POD="${POD_NAME:-${HOSTNAME:-}}"
    HA_PEER_POD="${HA_PEER_POD%-*}-$HA_PEER_INDEX"
    export HA_ROLE HA_PEER_INDEX HA_NODE_ID HA_PEER_ADDRESS HA_PEER_POD
fi

if [ -n "${VOLTRUS_CONFIG_TEMPLATE:-}" ]; then
    if [ ! -f "$VOLTRUS_CONFIG_TEMPLATE" ]; then
        echo "voltrus: VOLTRUS_CONFIG_TEMPLATE=$VOLTRUS_CONFIG_TEMPLATE does not exist" >&2
        exit 66
    fi
    awk '{
        line = $0; out = ""
        while (match(line, /\$\{[A-Z_][A-Z0-9_]*\}/)) {
            name = substr(line, RSTART + 2, RLENGTH - 3)
            out = out substr(line, 1, RSTART - 1)
            out = out ((name in ENVIRON) ? ENVIRON[name] : substr(line, RSTART, RLENGTH))
            line = substr(line, RSTART + RLENGTH)
        }
        print out line
    }' "$VOLTRUS_CONFIG_TEMPLATE" > "$CONFIG.tmp"
    mv "$CONFIG.tmp" "$CONFIG"
    echo "voltrus: rendered $CONFIG from $VOLTRUS_CONFIG_TEMPLATE"
elif [ ! -f "$CONFIG" ]; then
    secret=$(head -c 48 /dev/urandom | base64 | tr -d '\n/+=' | cut -c1-48)
    cp /etc/voltrus/config.yaml "$CONFIG"
    printf 'auth_secret: "%s"\n' "$secret" >> "$CONFIG"
    echo "voltrus: wrote $CONFIG with a new auth_secret"
fi

exec /usr/local/bin/voltrus "$CONFIG"
