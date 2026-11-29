#!/usr/bin/env bash
# The whole study of docs/benchmarks/opcua-ingest.md in one command: builds, baseline clients, every run, the
# tables and the charts.
#
#   scenarios/opcua-bench/study.sh [results dir]        (default target/opcua-bench-study)
#
# Every run is one bench.py call with the measured process limited to CPU_QUOTA % of one core and MEMORY_MAX
# (swap off); the simulator is not limited. Runs go round-robin (repeat, then cell, then client), so a period
# of load on the machine hits every client about equally. Results are appended to <dir>/results.jsonl; a
# second call adds runs (delete the file to start over). Then report.py writes <dir>/tables.md and the charts.
#
# Then the musl build once more at 10,000 tags under MemoryMax=64M (SKIP_MEMCAP=1 to leave it out), and the
# same for BIN_MUSL_BEFORE, a musl build of an older commit, if set.
#
# Settings (environment): REPEATS (3), WARMUP (20 s), WINDOW (60 s), CPU_QUOTA (100), MEMORY_MAX (512M),
# CELLS ("tags:rate_ms:change_pct ..."), CLIENTS (subset of the list below), SKIP_BUILD=1, DOCS=<dir> to write
# the charts there instead, TOOLS / BIN_GLIBC / BIN_MUSL to use other directories than target/.
#
# Clients:
#   voltrus         glibc release build with the counting allocator (allocations per value)
#   voltrus-musl    x86_64-unknown-linux-musl release build, as shipped (no counting allocator)
#   voltrus-nohist  the glibc build with persist_interval_secs: 86400, so no historian writes and no alarm/OEE
#                   evaluation happen in the window: the cost of ingest into the live cache alone
#   asyncua, node-opcua   baseline clients (clients/), installed by clients/setup.sh
#   telegraf          Telegraf opcua_listener, every value written to stdout in line protocol (outputs.file)
#   telegraf-discard  the same input, every value to outputs.discard (no serialisation; no latency figure)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=${1:-$root/target/opcua-bench-study}
mkdir -p "$out"
out=$(cd "$out" && pwd)
tools=${TOOLS:-$root/target/opcua-bench-tools}
glibc=${BIN_GLIBC:-$root/target/release}
musl=${BIN_MUSL:-$root/target/x86_64-unknown-linux-musl/release}
REPEATS=${REPEATS:-3}
CELLS=${CELLS:-"1000:1000:10 10000:1000:10 50000:1000:10 10000:100:100"}
CLIENTS=${CLIENTS:-"voltrus-musl voltrus voltrus-nohist asyncua node-opcua telegraf telegraf-discard"}
CPU_QUOTA=${CPU_QUOTA:-100}
MEMORY_MAX=${MEMORY_MAX:-512M}

if [[ -z ${SKIP_BUILD:-} ]]; then
  (cd "$root" && VOLTRUS_SKIP_UI_EMBED=1 cargo build --release --features alloc-count --bin voltrus --bin opcua-sim)
  # Locally zig provides the musl C toolchain; the release workflow uses musl-tools + clang instead.
  (cd "$root" && VOLTRUS_SKIP_UI_EMBED=1 cargo zigbuild --release --target x86_64-unknown-linux-musl --bin voltrus)
fi
"$here/clients/setup.sh" "$tools"

{
  echo "date: $(date -u +%Y-%m-%dT%H:%MZ)"
  echo "commit: $(git -C "$root" rev-parse --short HEAD)$(git -C "$root" diff --quiet HEAD -- src || echo ' + uncommitted changes in src/')"
  echo "cpu: $(lscpu | sed -n 's/^Model name: *//p'), $(nproc) logical CPUs"
  echo "kernel: $(uname -r)"
  echo "governor: $(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null || echo unknown)"
  echo "memory: $(free -m | awk '/^Mem:/ {print $2 " MiB"}')"
  echo "rustc: $(rustc -V)"
  echo "zig: $(zig version 2>/dev/null || echo none)"
  echo "systemd: $(systemd-run --version | head -1)"
  echo "python (harness): $(python3 -V)"
  sed 's/^/client: /' "$tools/versions.txt"
  echo "limits: CPUQuota=${CPU_QUOTA}% MemoryMax=${MEMORY_MAX} MemorySwapMax=0 (measured process only)"
  echo "runs: REPEATS=$REPEATS WARMUP=${WARMUP:-20} WINDOW=${WINDOW:-60}"
} > "$out/env.txt"
cat "$out/env.txt"

for rep in $(seq 1 "$REPEATS"); do
  for cell in $CELLS; do
    IFS=: read -r tags rate pct <<< "$cell"
    for client in $CLIENTS; do
      args=(--bin "$glibc" --client voltrus)
      case $client in
        voltrus-musl) args=(--bin "$musl" --sim-bin "$glibc" --client voltrus) ;;
        voltrus-nohist) args+=(--persist-secs 86400) ;;
        voltrus) ;;
        *) args=(--bin "$glibc" --client "$client" --tools "$tools") ;;
      esac
      echo "== rep $rep/$REPEATS  $client  $tags tags  $rate ms  $pct %" >&2
      python3 -I "$here/bench.py" "${args[@]}" --tags "$tags" --rate-ms "$rate" --change-pct "$pct" \
        --warmup "${WARMUP:-20}" --window "${WINDOW:-60}" --cpu-quota "$CPU_QUOTA" --memory-max "$MEMORY_MAX" \
        --label "$client" --out "$out/results.jsonl" \
        || echo "{\"label\": \"$client\", \"client\": \"$client\", \"tags\": $tags, \"rate_ms\": $rate, \"change_pct\": $pct, \"error\": \"bench.py failed\"}" >> "$out/results.jsonl"
    done
  done
done

# The Raspberry Pi memory target (64 MiB) as a hard limit: the musl build at 10,000 tags, 1 s, 10 %.
if [[ -z ${SKIP_MEMCAP:-} ]]; then
  for rep in $(seq 1 "$REPEATS"); do
    echo "== rep $rep/$REPEATS  voltrus-musl  MemoryMax=64M" >&2
    python3 -I "$here/bench.py" --bin "$musl" --sim-bin "$glibc" --client voltrus --tags 10000 --rate-ms 1000 \
      --change-pct 10 --warmup "${WARMUP:-20}" --window "${WINDOW:-60}" --cpu-quota "$CPU_QUOTA" --memory-max 64M \
      --label voltrus-musl-64M --out "$out/results.jsonl" \
      || echo '{"label": "voltrus-musl-64M", "client": "voltrus", "tags": 10000, "rate_ms": 1000, "change_pct": 10, "error": "bench.py failed"}' >> "$out/results.jsonl"
    # BIN_MUSL_BEFORE: a musl build of an older commit, run the same way (under the usual limit and under 64M).
    if [[ -n ${BIN_MUSL_BEFORE:-} ]]; then
      for mm in "$MEMORY_MAX" 64M; do
        label=voltrus-musl-before; [[ $mm == 64M ]] && label=voltrus-musl-before-64M
        echo "== rep $rep/$REPEATS  $label" >&2
        python3 -I "$here/bench.py" --bin "$BIN_MUSL_BEFORE" --sim-bin "$glibc" --client voltrus --tags 10000 \
          --rate-ms 1000 --change-pct 10 --warmup "${WARMUP:-20}" --window "${WINDOW:-60}" --cpu-quota "$CPU_QUOTA" \
          --memory-max "$mm" --label "$label" --out "$out/results.jsonl" \
          || echo "{\"label\": \"$label\", \"client\": \"voltrus\", \"tags\": 10000, \"rate_ms\": 1000, \"change_pct\": 10, \"error\": \"bench.py failed\"}" >> "$out/results.jsonl"
      done
    fi
  done
fi

python3 -I "$here/report.py" "$out/results.jsonl" --env "$out/env.txt" --charts "${DOCS:-$out}" > "$out/tables.md"
echo "tables: $out/tables.md" >&2
