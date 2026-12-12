#!/usr/bin/env bash
# Builds side by side (VARIANTS="name http modbus version;..."; default the three of v0.60.0), 3 interleaved rounds of 100 changes each (see latency-setup.sh).
set -u
cd "$(dirname "$0")/../e2e-latency"
out=${OUT:?set OUT to the results folder}
mkdir -p "$out"
export CHROMIUM=${CHROMIUM:-$HOME/.cache/ms-playwright/chromium_headless_shell-1255/chrome-headless-shell-linux64/chrome-headless-shell}
cg=/sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/app.slice
for r in 1 2 3; do
  IFS=';' read -ra list <<< "${VARIANTS:-base 3200 5502 0.59.0-local;new 3201 5512 0.60.0;newmqtt 3202 5513 0.60.0+mqtt}"
  for v in "${list[@]}"; do
    set -- $v
    node e2e-latency.mjs --product voltrus --password 'BenchPass-2026!' --changes 100 \
      --url "http://127.0.0.1:$2" --port "$3" --version "$4" --cgroup "$cg/ln-$1.service" \
      --out "$out/voltrus-$1-r$r.json" > "/tmp/ln-e2e-$1-r$r.log" 2>&1 || echo "FAIL $1 r$r"
  done
done
node summarize.mjs "$out"/*-r?.json
