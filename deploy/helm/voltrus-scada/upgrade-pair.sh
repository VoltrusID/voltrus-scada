#!/bin/sh
# Ordered upgrade of a Voltrus hot standby pair installed with this chart
# (mode: pair, updateStrategy OnDelete). Run it after `helm upgrade` (or an
# Argo CD sync) has changed the StatefulSet; the upgrade hook Job runs the same
# script. One node serves at every moment:
#
#   1. restart the standby on the new version; wait until it is ready and
#      streaming from the primary again;
#   2. controlled switchover (POST /api/v1/ha/force-failover on the primary):
#      the upgraded node becomes active, the old primary follows it;
#   3. restart the old primary on the new version; wait until it streams.
#
# usage: upgrade-pair.sh <release> [namespace]
# env:   VOLTRUS_ADMIN_PASSWORD  password of an admin (the switchover needs an
#                                admin session; API keys never get admin rights)
#        VOLTRUS_ADMIN_USER      default admin
#        TIMEOUT                 seconds per wait (default 300)
#        KUBECTL                 kubectl command (default kubectl)
set -eu
REL=${1:?usage: upgrade-pair.sh <release> [namespace]}
NS=${2:-default}
ADMIN_USER=${VOLTRUS_ADMIN_USER:-admin}
ADMIN_PASSWORD=${VOLTRUS_ADMIN_PASSWORD:?set VOLTRUS_ADMIN_PASSWORD (an admin password)}
TIMEOUT=${TIMEOUT:-300}
K=${KUBECTL:-kubectl}

log() { printf '%s  %s\n' "$(date +%H:%M:%S)" "$*"; }
# wget inside the pod itself: no port-forward, no extra tools in the image.
login() { # login <pod>: prints a session token (cookie voltrus_token)
    $K -n "$NS" exec "$1" -c voltrus -- wget -S -q -O /dev/null -T 10 \
        --header 'Content-Type: application/json' \
        --post-data "{\"username\":\"$ADMIN_USER\",\"password\":\"$ADMIN_PASSWORD\"}" \
        http://127.0.0.1:3000/api/v1/auth/login 2>&1 | sed -n 's/.*[Ss]et-[Cc]ookie: voltrus_token=\([^;]*\).*/\1/p' | head -1
}
call() { # call <pod> <token> <path> [post]
    if [ "${4:-}" = post ]; then
        $K -n "$NS" exec "$1" -c voltrus -- wget -q -O - -T 120 --header "Cookie: voltrus_token=$2" --post-data '' "http://127.0.0.1:3000$3"
    else
        $K -n "$NS" exec "$1" -c voltrus -- wget -q -O - -T 5 --header "Cookie: voltrus_token=$2" "http://127.0.0.1:3000$3"
    fi
}
TOKEN=""
api() { # api <pod> <path> [post]: signs in once, again only when the session is refused
    if [ -n "$TOKEN" ] && call "$1" "$TOKEN" "$2" "${3:-}"; then return 0; fi
    TOKEN=$(login "$1")
    [ -n "$TOKEN" ] || { log "cannot sign in on $1 as $ADMIN_USER"; return 1; }
    call "$1" "$TOKEN" "$2" "${3:-}"
}
is_active() { $K -n "$NS" exec "$1" -c voltrus -- wget -q -O /dev/null -T 5 http://127.0.0.1:3000/api/v1/ha/active 2>/dev/null; }
desired_revision() { $K -n "$NS" get statefulset "$REL" -o jsonpath='{.status.updateRevision}'; }
pod_revision() { $K -n "$NS" get pod "$1" -o jsonpath='{.metadata.labels.controller-revision-hash}' 2>/dev/null; }

wait_until() { # wait_until <description> <command...>
    d=$1; shift; t0=$(date +%s)
    until "$@" >/dev/null 2>&1; do
        [ $(( $(date +%s) - t0 )) -lt "$TIMEOUT" ] || { log "TIMEOUT after ${TIMEOUT}s: $d"; exit 1; }
        sleep 1
    done
    log "ok: $d ($(( $(date +%s) - t0 )) s)"
}
streaming() { api "$1" /api/v1/ha/status | grep -q '"sync_state":"streaming"'; }
ready_on_new() { [ "$(pod_revision "$1")" = "$(desired_revision)" ] && \
    [ "$($K -n "$NS" get pod "$1" -o jsonpath='{.status.conditions[?(@.type=="Ready")].status}')" = True ]; }
restart_on_new() { # restart_on_new <pod>
    if [ "$(pod_revision "$1")" = "$(desired_revision)" ]; then
        log "$1 already runs the desired revision"; return
    fi
    log "restarting $1 on revision $(desired_revision)"
    $K -n "$NS" delete pod "$1" --wait=false >/dev/null
    sleep 2
    wait_until "$1 ready on the new revision" ready_on_new "$1"
}

P0=$REL-0 P1=$REL-1
if [ "$(pod_revision "$P0")" = "$(desired_revision)" ] && [ "$(pod_revision "$P1")" = "$(desired_revision)" ]; then
    log "both nodes already run revision $(desired_revision): nothing to do"
    exit 0
fi
some_active() { is_active "$P0" || is_active "$P1"; }
wait_until "an active node" some_active
if is_active "$P0"; then ACTIVE=$P0 STANDBY=$P1; else ACTIVE=$P1 STANDBY=$P0; fi
log "active: $ACTIVE, standby: $STANDBY, desired revision: $(desired_revision)"
wait_until "$STANDBY streaming before the upgrade" streaming "$STANDBY"

# 1. the standby first
restart_on_new "$STANDBY"
wait_until "$STANDBY streaming from $ACTIVE" streaming "$STANDBY"

# 2. hand the active role over (no data loss, about 0.3 s measured by the authors)
if [ "$(pod_revision "$ACTIVE")" != "$(desired_revision)" ]; then
    log "switchover: $ACTIVE -> $STANDBY"
    api "$ACTIVE" "/api/v1/ha/force-failover?wait_secs=60" post | head -c 300; echo
    wait_until "$STANDBY active" is_active "$STANDBY"
    # 3. the old primary, now the standby
    restart_on_new "$ACTIVE"
    wait_until "$ACTIVE streaming from $STANDBY" streaming "$ACTIVE"
fi
log "pair upgraded: active $(is_active "$P0" && echo "$P0" || echo "$P1"), both on $(desired_revision)"
