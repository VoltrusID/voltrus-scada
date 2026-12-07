#!/usr/bin/env bash
# Lab: one upgrade of a compose install, for measure.sh. It changes
# VOLTRUS_BUILD_ID (and VOLTRUS_IMAGE when given) in the env file, which changes
# the containers' settings, so compose recreates them; x-voltrus-version shows
# <version>+<build id>.
#   upgrade.sh single <env-file> <build-id> [image]   docker compose up -d --wait (deploy/compose/compose.yaml)
#   upgrade.sh pair   <env-file> <build-id> [image]   deploy/compose/upgrade-pair.sh (ordered)
# Project name: voltrus-lab-scada (one of the two at a time).
set -euo pipefail
MODE=$1 ENV=$(realpath "$2") ID=$3 IMG=${4:-}
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../../.." && pwd)
sed -i "s|^VOLTRUS_BUILD_ID=.*|VOLTRUS_BUILD_ID=$ID|" "$ENV"
[ -z "$IMG" ] || sed -i "s|^VOLTRUS_IMAGE=.*|VOLTRUS_IMAGE=$IMG|" "$ENV"
case $MODE in
  single)
    docker compose -p voltrus-lab-scada --env-file "$ENV" -f "$ROOT/deploy/compose/compose.yaml" \
      -f "$HERE/compose.lab.yaml" up -d --wait ;;
  pair)
    set -a; . "$ENV"; set +a
    export COMPOSE="docker compose -p voltrus-lab-scada --env-file $ENV -f $ROOT/deploy/compose/compose.pair.yaml -f $HERE/compose.lab.pair.yaml"
    export NODE0_URL=http://127.0.0.1:$VOLTRUS_NODE0_PORT NODE1_URL=http://127.0.0.1:$VOLTRUS_NODE1_PORT
    export VOLTRUS_ADMIN_PASSWORD=${VOLTRUS_ADMIN_PASSWORD:-$(cat "$HOME/.cache/voltrus-lab-admin")}
    "$ROOT/deploy/compose/upgrade-pair.sh" ;;
  *) echo "mode: single or pair" >&2; exit 2 ;;
esac
