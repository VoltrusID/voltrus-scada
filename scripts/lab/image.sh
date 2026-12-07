#!/usr/bin/env bash
# Package a Linux musl voltrus binary as the Voltrus image (Dockerfile target
# `prebuilt`, the same layout CI builds from source) and push it to the lab
# registry. usage: image.sh <binary> <repo:tag>    e.g. image.sh dist/voltrus voltrus/scada:0.55.2
# Prints the pushed digest. Images are labelled voltrus-lab=1 (down.sh removes them).
set -euo pipefail
cd "$(dirname "$0")"; source ./lib.sh
BIN=$(realpath "$1"); REF=$2
ROOT=$(cd ../.. && pwd)
CTX=$(mktemp -d "$HOME/.cache/voltrus-lab-ctx.XXXX")
trap 'rm -rf "$CTX"' EXIT
mkdir -p "$CTX/dist" "$CTX/deploy"
cp "$ROOT/Dockerfile" "$CTX/"
cp -r "$ROOT/deploy/docker" "$CTX/deploy/"
install -m 755 "$BIN" "$CTX/dist/voltrus"
docker build -q --target prebuilt --label voltrus-lab=1 -t "localhost:$REG_PORT/$REF" "$CTX" >/dev/null
docker push -q "localhost:$REG_PORT/$REF" >/dev/null
crane digest --insecure "localhost:$REG_PORT/$REF"
