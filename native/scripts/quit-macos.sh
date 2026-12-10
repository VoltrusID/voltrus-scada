#!/usr/bin/env bash
# Time ⌘Q in the real app: the console opens (signed in to a live server,
# then on a Studio project with its own runtime), ⌘Q is typed into the
# window (--keys cmd-q, the keymap route the key takes), and the console
# traces when the quit began (VOLTRUS_QUIT_TRACE); quit-watch notes when
# the window left the screen and when the process ended. RUNS times each.
# QUIT_MAX_MS: fail when the window stays longer than this after ⌘Q.
# Usage: native/scripts/quit-macos.sh <app bundle> <report file>
# Needs VOLTRUS_NATIVE_URL, VOLTRUS_NATIVE_USER and VOLTRUS_NATIVE_PASSWORD.
set -euo pipefail

app="$1"
report="$2"
here="$(cd "$(dirname "$0")" && pwd)"
binary="$app/Contents/MacOS/voltrus-native"
runs="${RUNS:-3}"
helper="$(mktemp -d)/quit-watch"
swiftc -O -o "$helper" "$here/quit-watch.swift"

cases=(
  "signed-in|--sign-in --page overview --appearance dark --keys cmd-q"
  "studio|--project @PROJECT@ --page project --appearance dark --keys cmd-q"
)

: > "$report"
printf '%-10s %4s %12s %10s\n' case run window_ms exit_ms >> "$report"
failed=0
for entry in "${cases[@]}"; do
  name="${entry%%|*}"
  for run in $(seq 1 "$runs"); do
    read -r -a args <<< "${entry#*|}"
    args=("${args[@]/@PROJECT@/$(mktemp -d)/substation}")
    trace="$(mktemp)"
    out="$(VOLTRUS_QUIT_TRACE="$trace" "$helper" "$binary" "${args[@]}")"
    start="$(awk '$1 == "quit_start" { print $2; exit }' "$trace")"
    gone="$(awk '$1 == "window_gone" { print $2 }' <<< "$out")"
    ended="$(awk '$1 == "exit" { print $2 }' <<< "$out")"
    if [ -z "$start" ] || [ "$ended" = "none" ]; then
      echo "::error::$name run $run: no quit traced (trace: $(cat "$trace"); watch: $out)"
      failed=1
      continue
    fi
    window_ms=$(( ${gone/none/$ended} - start ))
    exit_ms=$(( ended - start ))
    printf '%-10s %4s %12s %10s\n' "$name" "$run" "$window_ms" "$exit_ms" >> "$report"
    if [ -n "${QUIT_MAX_MS:-}" ] && [ "$window_ms" -gt "$QUIT_MAX_MS" ]; then
      echo "::error::$name run $run: the window stayed ${window_ms} ms after ⌘Q (limit ${QUIT_MAX_MS} ms)"
      failed=1
    fi
    rm -f "$trace"
  done
done

echo "── ⌘Q timing (ms after the quit began) ──"
cat "$report"
{
  echo "### ⌘Q timing (ms after the quit began)"
  echo '```'
  cat "$report"
  echo '```'
} >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
exit "$failed"
