#!/usr/bin/env bash
# Start one Voltrus SCADA build for the e2e latency benchmark, as a systemd user
# service (its own cgroup for --cgroup), configured like the published setup:
# 100 uint16 tags polled every 50 ms. Optional MQTT publisher of all 100 tags;
# EXTRA_YAML is appended to the config (e.g. driver_isolation).
#   latency-setup.sh <name> <binary> <http port> <modbus port> [mqtt port]
set -euo pipefail
name=$1 bin=$2 http=$3 modbus=$4 mqtt=${5:-}
here=$(cd "$(dirname "$0")" && pwd)
dir=${LN_DIR:-/tmp}/ln-lat-$name
rm -rf "$dir"; mkdir -p "$dir"
python3 "$here/../e2e-latency/setups/voltrus-config.py" "$dir" 50
sed -i "s/server_port: 3200/server_port: $http/; s/port: 5502/port: $modbus/" "$dir/voltrus.yaml"
if [ -n "$mqtt" ]; then
  sed -i "s/^devices:/mqtt_publisher:\n  host: 127.0.0.1\n  port: $mqtt\n  topic_prefix: bench\ndevices:/" "$dir/voltrus.yaml"
fi
if [ -n "${EXTRA_YAML:-}" ]; then printf '%s\n' "$EXTRA_YAML" >> "$dir/voltrus.yaml"; fi
systemd-run --user --unit "ln-$name" --working-directory="$dir" "$bin" voltrus.yaml
python3 "$here/prep_voltrus.py" "http://127.0.0.1:$http" "$dir" "BenchPass-2026!"
echo "cgroup: /sys/fs/cgroup$(systemctl --user show -p ControlGroup --value "ln-$name")"
