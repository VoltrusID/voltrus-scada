#!/usr/bin/env bash
# Lab: take over the generated admin account on a fresh install and create a
# read-only API key for the probe. usage: bootstrap-admin.sh <pod>
# Compose: EXEC="docker exec <container>" bootstrap-admin.sh - (runs in that container).
# Writes $HOME/.cache/voltrus-lab-admin (password) and $HOME/.cache/voltrus-lab-key (API key).
set -euo pipefail
cd "$(dirname "$0")"; source ./lib.sh
POD=$1
PW_FILE=$HOME/.cache/voltrus-lab-admin KEY_FILE=$HOME/.cache/voltrus-lab-key
[ -f "$PW_FILE" ] || head -c 24 /dev/urandom | base64 | tr -d '/+=' | cut -c1-20 | sed 's/$/-Lab1/' > "$PW_FILE"
NEW=$(cat "$PW_FILE")
x() { if [ -n "${EXEC:-}" ]; then $EXEC "$@"; else k -n "$NS" exec "$POD" -c voltrus -- "$@"; fi; }
post() { # post <path> <json> [cookie]  -> prints "set-cookie token" then body
  x wget -S -q -O - -T 10 --header 'Content-Type: application/json' ${3:+--header "Cookie: voltrus_token=$3"} --post-data "$2" "http://127.0.0.1:3000$1" 2>&1
}
token() { sed -n 's/.*[Ss]et-[Cc]ookie: voltrus_token=\([^;]*\).*/\1/p' | head -1; }

if INIT=$(x cat /data/initial-admin-password 2>/dev/null); then
  INIT=$(echo "$INIT" | tr -d '\r\n')
  T=$(post /api/v1/auth/login "{\"username\":\"admin\",\"password\":\"$INIT\"}" | token)
  post /api/v1/auth/change-password "{\"old_password\":\"$INIT\",\"new_password\":\"$NEW\"}" "$T" >/dev/null || true
fi
T=$(post /api/v1/auth/login "{\"username\":\"admin\",\"password\":\"$NEW\"}" | token)
[ -n "$T" ] || { echo "cannot sign in as admin" >&2; exit 1; }
KEY=$(post /api/v1/api-keys '{"name":"voltrus-lab-probe","role":"api"}' "$T" | sed -n 's/.*"key":"\([^"]*\)".*/\1/p' | head -1)
[ -n "$KEY" ] || { echo "cannot create the API key" >&2; exit 1; }
echo "$KEY" > "$KEY_FILE"
echo "admin password in $PW_FILE, probe API key in $KEY_FILE"
