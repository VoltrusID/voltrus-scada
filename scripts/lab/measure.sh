#!/usr/bin/env bash
# Run one change (an upgrade, a failover) under the 0.25 s probe and record the
# result. usage: measure.sh <label> <url> <command...>
#   label   run name (CSV rows and the raw probe file use it)
#   url     base URL the probe calls (the operator Service: http://127.0.0.1:29080)
# env:    PROBE_VIA  what the URL is, for the CSV note (default "the operator Service")
# The probe starts 10 s before the command and runs until 20 s after it returns.
# Raw probes: docs/benchmarks/upgrade-runs/<label>.jsonl.gz; summary rows:
# docs/benchmarks/upgrade-availability.csv (date,run,metric,value,unit,note).
set -euo pipefail
cd "$(dirname "$0")"; source ./lib.sh
LABEL=$1 URL=$2; shift 2
ROOT=$(cd ../.. && pwd)
OUT=$ROOT/docs/benchmarks/upgrade-runs/$LABEL.jsonl
CSV=$ROOT/docs/benchmarks/upgrade-availability.csv
mkdir -p "$(dirname "$OUT")"
[ -f "$CSV" ] || echo "date,run,metric,value,unit,note" > "$CSV"
export VOLTRUS_API_KEY=$(cat "$HOME/.cache/voltrus-lab-key")
python3 upgrade_probe.py run "$URL" 3600 "$OUT" & P=$!
trap 'kill $P 2>/dev/null || true' EXIT
sleep 10
t0=$(date +%s.%N)
"$@"
t1=$(date +%s.%N)
sleep 20
kill $P; wait $P 2>/dev/null || true
CMD_S=$(python3 -c "print(round($t1-$t0,1))")
S=$(python3 upgrade_probe.py summary "$OUT" | tail -1)
echo "$S"
gzip -9f "$OUT"
d=$(date -Iseconds)
python3 - "$S" "$CSV" "$d" "$LABEL" "$CMD_S" "${*//$ROOT\//}" "${PROBE_VIA:-the operator Service}" <<'PY'
import json, sys
s, csv, d, label, cmd_s, cmd, via = json.loads(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5], sys.argv[6], sys.argv[7]
note = f"{s['probes']} probes @0.25 s through {via}"
rows = [("failed_requests", s["failures"], "count", note), ("longest_unavailable_s", s["longest_gap_s"], "s", ""),
        ("max_live_data_age_s", s["max_data_age_s"], "s", "newest device ts_ms vs probe time"),
        ("command_s", cmd_s, "s", cmd.replace(",", ";")[:120]),
        ("versions_seen", " -> ".join(dict.fromkeys(s["versions"])).replace(",", ";"), "", "distinct, in order of first appearance")]
if s.get("active_share") is not None:
    rows += [("active_node_share", s["active_share"], "ratio", "probes whose GET /api/v1/ha/active through the same address reached the active node"),
             ("longest_without_active_s", s["longest_without_active_s"], "s", "")]
with open(csv, "a") as f:
    for m, v, u, n in rows:
        f.write(f"{d},{label},{m},{v},{u},{n}\n")
PY
