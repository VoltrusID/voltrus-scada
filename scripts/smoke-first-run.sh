#!/usr/bin/env bash
# Browser smoke run of the first use (client/e2e/first-run.smoke.mjs): starts a
# server binary for the first time in an empty temporary directory, installs
# playwright-core there and runs the smoke headless with the system Chrome.
#
# Usage: scripts/smoke-first-run.sh target/release/voltrus [screenshot-dir]
#   CHROMIUM=/path/to/chrome   browser to drive (default: google-chrome, chromium)
#   PORT                       server port (default 3995)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
bin="$(cd "$(dirname "${1:?usage: smoke-first-run.sh path/to/voltrus [shots]}")" && pwd)/$(basename "$1")"
shots="${2:-}"
[ -z "$shots" ] || { mkdir -p "$shots"; shots="$(cd "$shots" && pwd)"; }
port="${PORT:-3995}"
dir="$(mktemp -d)"
pid=""
cleanup() { [ -n "$pid" ] && kill "$pid" 2>/dev/null || true; rm -rf "$dir"; }
trap cleanup EXIT

browser="${CHROMIUM:-$(command -v google-chrome || command -v chromium || command -v chromium-browser || true)}"
[ -n "$browser" ] || { echo "no Chrome or Chromium found; set CHROMIUM"; exit 1; }

cat > "$dir/config.yaml" <<EOF
server_host: 127.0.0.1
server_port: $port
db_path: data.db
EOF

cd "$dir"
# A build without the embedded UI (debug) serves ./static; a release binary embeds it.
[ -f "$root/static/index.html" ] && ln -s "$root/static" static
"$bin" config.yaml > server.log 2>&1 &
pid=$!
base="http://127.0.0.1:$port"
for _ in $(seq 1 300); do
  curl -fsS "$base/api/v1/health" > /dev/null 2>&1 && break
  kill -0 "$pid" 2>/dev/null || { tail -40 server.log; echo "server exited"; exit 1; }
  sleep 0.1
done
[ -f initial-admin-password ] || { tail -40 server.log; echo "no initial-admin-password"; exit 1; }

npm install --prefix "$dir/pw" --no-save --no-audit --no-fund --silent playwright-core@1 > /dev/null

VOLTRUS_URL="$base" VOLTRUS_INITIAL_PASSWORD="$(cat initial-admin-password)" CHROMIUM="$browser" \
  PLAYWRIGHT_CORE="$dir/pw/node_modules/playwright-core/index.js" \
  node "$root/client/e2e/first-run.smoke.mjs" ${shots:+"$shots"} \
  || { echo "--- server.log (tail)"; tail -40 "$dir/server.log"; exit 1; }
