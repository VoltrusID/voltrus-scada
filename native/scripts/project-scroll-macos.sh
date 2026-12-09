#!/usr/bin/env bash
# The Project page of a Studio project, scrolled like a trackpad: a fling far
# past its end, then back to the top. At every stop the page area must show
# content: in 0.3.2 the page scrolled on into thousands of pixels of empty
# space below its cards and looked blank. Captures land in <output dir>.
# Usage: native/scripts/project-scroll-macos.sh <app bundle> <output dir>
set -euo pipefail

app="$1"
out="$2"
here="$(cd "$(dirname "$0")" && pwd)"
binary="$app/Contents/MacOS/voltrus-native"
mkdir -p "$out"
tmp="$(mktemp -d)"
swiftc -O -o "$tmp/window-id" "$here/window-id.swift"
swiftc -O -o "$tmp/scroll" "$here/scroll-window.swift"
swiftc -O -o "$tmp/page-drawn" "$here/page-drawn.swift"

ready="$tmp/ready"
env VOLTRUS_NATIVE_READY_FILE="$ready" "$binary" --window 1000x630 \
  --project "$tmp/substation" --page project --appearance dark > "$out/console.log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true' EXIT
id=""
for _ in $(seq 1 60); do
  if id="$("$tmp/window-id" "$pid" 2>/dev/null)"; then break; fi
  sleep 0.5
done
[ -n "$id" ] || { echo "::error::no console window appeared"; exit 1; }
for _ in $(seq 1 75); do [ -e "$ready" ] && break; sleep 0.2; done
sleep 3

status=0
check() {
  sleep 1
  screencapture -o -x -l "$id" "$out/$1.png"
  if ! "$tmp/page-drawn" "$out/$1.png"; then
    echo "::error::the Project page is blank $2 ($1.png)"
    status=1
  fi
}
check project-top "at the top"
"$tmp/scroll" "$pid" -30 10
check project-scrolled "scrolled down a little"
"$tmp/scroll" "$pid" -60 40
check project-end "after a fling past its end"
"$tmp/scroll" "$pid" -60 40
check project-end-again "after a second fling past its end"
"$tmp/scroll" "$pid" 60 60
check project-back "scrolled back to the top"
exit "$status"
