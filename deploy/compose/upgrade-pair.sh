#!/bin/sh
# Ordered upgrade of a Voltrus hot standby pair run with Docker Compose
# (compose.pair.yaml on one host, or compose.node.yaml on two). The same order
# as the Helm chart's upgrade-pair.sh, so one node serves at every moment:
#
#   1. recreate the standby on the new image/config; wait until it is ready
#      and streaming from the active node again;
#   2. controlled switchover (POST /api/v1/ha/force-failover on the active
#      node): the upgraded node becomes active, the other one follows it;
#   3. recreate the old active node; wait until it is ready and streaming;
#   4. recreate the witness (and router) if their settings changed.
#
# First change the image (VOLTRUS_IMAGE in .env, on every host) or the config
# template, then run this. It always switches over once (no data loss, about
# 0.3 s), even when nothing changed.
#
# usage: upgrade-pair.sh
# env:   VOLTRUS_ADMIN_PASSWORD  password of an admin (the switchover needs an admin
#                                session; API keys never get admin rights)
#        VOLTRUS_ADMIN_USER      default admin
#        NODE0_URL, NODE1_URL    each node's own address, reachable from here
#                                (default http://127.0.0.1:3001 and :3002, compose.pair.yaml)
#        NODE0_UP, NODE1_UP      command that recreates that node on the new
#                                settings and returns once it is up (default:
#                                $COMPOSE up -d --no-deps --wait voltrus-<n>).
#                                Two hosts: e.g. NODE0_UP="ssh host-a 'cd /opt/voltrus && docker compose -f compose.node.yaml up -d --wait'"
#        WITNESS_UP              the same for the witness and router (default:
#                                $COMPOSE up -d --no-deps witness router; empty: skip)
#        COMPOSE                 default: docker compose -f <this directory>/compose.pair.yaml
#        FORCE_RECREATE=1        recreate the nodes even when compose sees no change
#                                (needed after editing only config.pair.yaml: compose
#                                does not look into mounted files)
#        TIMEOUT                 seconds per wait (default 300)
# Needs curl.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ADMIN_USER=${VOLTRUS_ADMIN_USER:-admin}
ADMIN_PASSWORD=${VOLTRUS_ADMIN_PASSWORD:?set VOLTRUS_ADMIN_PASSWORD (an admin password)}
TIMEOUT=${TIMEOUT:-300}
COMPOSE=${COMPOSE:-docker compose -f $HERE/compose.pair.yaml}
NODE0_URL=${NODE0_URL:-http://127.0.0.1:3001}
NODE1_URL=${NODE1_URL:-http://127.0.0.1:3002}
F=""; [ "${FORCE_RECREATE:-0}" = 1 ] && F=--force-recreate
NODE0_UP=${NODE0_UP:-$COMPOSE up -d --no-deps --wait $F voltrus-0}
NODE1_UP=${NODE1_UP:-$COMPOSE up -d --no-deps --wait $F voltrus-1}
WITNESS_UP=${WITNESS_UP-$COMPOSE up -d --no-deps witness router}
JARS=$(mktemp -d)
trap 'rm -rf "$JARS"' EXIT

log() { printf '%s  %s\n' "$(date +%H:%M:%S)" "$*"; }
url() { if [ "$1" = 0 ]; then echo "$NODE0_URL"; else echo "$NODE1_URL"; fi; }
up() { if [ "$1" = 0 ]; then sh -c "$NODE0_UP"; else sh -c "$NODE1_UP"; fi; }
login() { # login <n>: a session cookie in the node's jar
    curl -sf -o /dev/null -m 10 -c "$JARS/$1" -H 'Content-Type: application/json' \
        -d "{\"username\":\"$ADMIN_USER\",\"password\":\"$ADMIN_PASSWORD\"}" "$(url "$1")/api/v1/auth/login"
}
api() { # api <n> <path> [post]: signs in when there is no session or it was refused
    m=GET; [ "${3:-}" = post ] && m=POST
    t=5; [ "$m" = POST ] && t=120
    if [ -s "$JARS/$1" ] && curl -sf -m "$t" -X "$m" -b "$JARS/$1" "$(url "$1")$2"; then return 0; fi
    login "$1" || { log "cannot sign in on node $1 ($(url "$1")) as $ADMIN_USER"; return 1; }
    curl -sf -m "$t" -X "$m" -b "$JARS/$1" "$(url "$1")$2"
}
is_active() { curl -sf -o /dev/null -m 5 "$(url "$1")/api/v1/ha/active"; }
ready() { curl -sf -o /dev/null -m 5 "$(url "$1")/api/v1/health/ready"; }
streaming() { api "$1" /api/v1/ha/status | grep -q '"sync_state":"streaming"'; }
version() { curl -s -m 5 -o /dev/null -D - "$(url "$1")/api/v1/health/live" | sed -n 's/^[Xx]-[Vv]oltrus-[Vv]ersion: *\([^\r]*\).*/\1/p'; }
some_active() { is_active 0 || is_active 1; }

wait_until() { # wait_until <description> <command...>
    d=$1; shift; t0=$(date +%s)
    until "$@" >/dev/null 2>&1; do
        [ $(( $(date +%s) - t0 )) -lt "$TIMEOUT" ] || { log "TIMEOUT after ${TIMEOUT}s: $d"; exit 1; }
        sleep 1
    done
    log "ok: $d ($(( $(date +%s) - t0 )) s)"
}
recreate() { # recreate <n>
    log "recreating node $1 (was $(version "$1"))"
    up "$1"
    wait_until "node $1 ready" ready "$1"
    log "node $1 runs $(version "$1")"
}

wait_until "an active node" some_active
if is_active 0; then A=0 S=1; else A=1 S=0; fi
log "active: node $A ($(url $A)), standby: node $S ($(url $S))"
wait_until "node $S streaming before the upgrade" streaming "$S"

# 1. the standby first
recreate "$S"
wait_until "node $S streaming from node $A" streaming "$S"

# 2. hand the active role over
log "switchover: node $A -> node $S"
api "$A" "/api/v1/ha/force-failover?wait_secs=60" post | head -c 300; echo
wait_until "node $S active" is_active "$S"

# 3. the old active node, now the standby
recreate "$A"
wait_until "node $A streaming from node $S" streaming "$A"

# 4. witness and router (only recreated if their settings changed)
if [ -n "$WITNESS_UP" ]; then
    sh -c "$WITNESS_UP"
    wait_until "an active node after the witness" some_active
fi
log "pair upgraded: active node $S, node 0 $(version 0), node 1 $(version 1)"
