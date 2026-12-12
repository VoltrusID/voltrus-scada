#!/usr/bin/env bash
# Runs the whole study: fresh TimescaleDB and QuestDB containers (2 CPUs and
# 4 GiB each), then for each store: load HOURS hours of 1,000 tags at 1 s,
# queries, size; then the live test REPS times, the stores interleaved.
# Results: one JSON line per measurement in $OUT.
set -euo pipefail
cd "$(dirname "$0")"
HOURS=${HOURS:-24}
REPS=${REPS:-3}
LIVE_SECS=${LIVE_SECS:-180}
LIVE_TAGS=${LIVE_TAGS:-10000}
TS_IMAGE=${TS_IMAGE:-timescale/timescaledb:2.32.2-pg17}
QDB_IMAGE=${QDB_IMAGE:-questdb/questdb:10.3.0}
OUT=${OUT:-../../docs/benchmarks/historian-sinks/results.jsonl}
SQLITE=${SQLITE:-/tmp/hs-bench/voltrus.db}
# RESUME=1 keeps $OUT and the running containers and skips the phases
# already in it (a run is long; the build directory may be cleaned meanwhile).
RESUME=${RESUME:-0}

VOLTRUS_SKIP_UI_EMBED=1 cargo build --release -q
# Run a copy: a shared or cached target directory can be cleaned mid-run.
mkdir -p "$(dirname "$SQLITE")"
B="$(dirname "$SQLITE")/historian-sinks"
cp "$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)/release/historian-sinks" "$B"
mkdir -p "$(dirname "$OUT")"
done_phase() { [[ $RESUME == 1 ]] && [[ -n $(jq -c --arg p "$1" --arg s "$2" 'select(.phase==$p and .store==$s)' "$OUT" 2>/dev/null) ]]; }
if [[ $RESUME != 1 ]]; then
: > "$OUT"

docker rm -f hs-timescale hs-questdb >/dev/null 2>&1 || true
docker run -d --name hs-timescale --cpus 2 --memory 4g -e POSTGRES_PASSWORD=bench \
  -p 127.0.0.1:55432:5432 "$TS_IMAGE" >/dev/null
docker run -d --name hs-questdb --cpus 2 --memory 4g \
  -p 127.0.0.1:59000:9000 -p 127.0.0.1:58812:8812 "$QDB_IMAGE" >/dev/null
until docker exec hs-timescale pg_isready -U postgres -q 2>/dev/null && \
      docker exec hs-timescale psql -U postgres -tAc 'select 1' >/dev/null 2>&1; do sleep 1; done
sleep 5  # the image restarts PostgreSQL once after its first setup
until docker exec hs-timescale psql -U postgres -tAc 'select 1' >/dev/null 2>&1; do sleep 1; done
until curl -sf 'http://127.0.0.1:59000/exec?query=select%201' >/dev/null; do sleep 1; done

host=$(jq -nc --arg date "$(date -u +%FT%TZ)" --arg commit "$(git rev-parse --short HEAD)" \
  --arg cpu "$(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | xargs)" \
  --arg kernel "$(uname -r)" --arg mem "$(free -m | awk '/Mem:/{print $2}') MiB" \
  --arg ts "$(docker exec hs-timescale psql -U postgres -tAc "select version() || ', timescaledb ' || extversion from pg_extension where extname='timescaledb'")" \
  --arg qdb "$(curl -s 'http://127.0.0.1:59000/exec?query=select%20build()' | jq -r '.dataset[0][0]')" \
  --arg ts_image "$TS_IMAGE@$(docker image inspect "$TS_IMAGE" -f '{{index .RepoDigests 0}}' | cut -d@ -f2)" \
  --arg qdb_image "$QDB_IMAGE@$(docker image inspect "$QDB_IMAGE" -f '{{index .RepoDigests 0}}' | cut -d@ -f2)" \
  --argjson hours "$HOURS" --argjson reps "$REPS" --argjson live_secs "$LIVE_SECS" --argjson live_tags "$LIVE_TAGS" \
  '{phase:"host",date:$date,commit:$commit,cpu:$cpu,kernel:$kernel,memory:$mem,timescale:$ts,questdb:$qdb,
    timescale_image:$ts_image,questdb_image:$qdb_image,server_limits:"2 CPUs, 4 GiB",
    hours:$hours,reps:$reps,live_secs:$live_secs,live_tags:$live_tags}')
echo "$host" | tee -a "$OUT"
fi

for s in sqlite timescale questdb; do
  done_phase load_total "$s" || $B load "$s" --hours "$HOURS" | tee -a "$OUT"
  done_phase query "$s" || $B query "$s" --hours "$HOURS" --reps 7 | tee -a "$OUT"
  done_phase size "$s" || $B size "$s" --hours "$HOURS" | tee -a "$OUT"
done
for r in $(seq 1 "$REPS"); do
  for s in sqlite timescale questdb; do
    $B live "$s" --tags "$LIVE_TAGS" --secs "$LIVE_SECS" --hours "$HOURS" --start-hour $((HOURS + r)) \
      | jq -c --argjson rep "$r" '. + {rep:$rep}' | tee -a "$OUT"
  done
done
