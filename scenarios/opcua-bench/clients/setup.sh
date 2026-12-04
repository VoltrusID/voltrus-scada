#!/usr/bin/env bash
# Installs the baseline OPC UA clients, pinned, into one directory (default target/opcua-bench-tools):
# nothing global, no root. Re-running it skips what is already there.
#   clients/setup.sh [tools dir]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tools=${1:-${TOOLS:-$here/../../../target/opcua-bench-tools}}
mkdir -p "$tools"
tools=$(cd "$tools" && pwd)

ASYNCUA=2.1.0                 # Python, FreeOpcUa (https://github.com/FreeOpcUa/opcua-asyncio)
NODE_OPCUA=2.160.0            # node-opcua-client; the version node-red-contrib-opcua 0.2.355 depends on
TELEGRAF=1.40.4               # inputs.opcua_listener, gopcua
TELEGRAF_SHA256=f7f255210961a6dc1601b3ef987c6547116d88a8d64438a5a0b644b8357d577b

if [[ ! -x $tools/venv/bin/python ]] || ! "$tools/venv/bin/python" -c "import asyncua" 2>/dev/null; then
  python3 -m venv "$tools/venv"
  "$tools/venv/bin/pip" install --quiet --disable-pip-version-check "asyncua==$ASYNCUA"
fi

if [[ ! -d $tools/node/node_modules/node-opcua-client ]]; then
  mkdir -p "$tools/node"
  npm install --prefix "$tools/node" --no-audit --no-fund --silent "node-opcua-client@$NODE_OPCUA"
fi

if [[ ! -x $tools/telegraf/telegraf ]]; then
  mkdir -p "$tools/dl" "$tools/telegraf"
  tgz=$tools/dl/telegraf-${TELEGRAF}_linux_amd64.tar.gz
  [[ -f $tgz ]] || curl -sSL -o "$tgz" "https://dl.influxdata.com/telegraf/releases/telegraf-${TELEGRAF}_linux_amd64.tar.gz"
  echo "$TELEGRAF_SHA256  $tgz" | sha256sum -c --quiet
  tar xzf "$tgz" -C "$tools/telegraf" --strip-components=3 "telegraf-$TELEGRAF/usr/bin/telegraf"
fi

{
  echo "asyncua $("$tools/venv/bin/python" -c 'import asyncua, sys; print(asyncua.__version__ if hasattr(asyncua, "__version__") else "")') (Python $("$tools/venv/bin/python" -c 'import platform; print(platform.python_version())'))"
  echo "node-opcua-client $(node -p "require('$tools/node/node_modules/node-opcua-client/package.json').version") (Node.js $(node -v))"
  "$tools/telegraf/telegraf" --version
} > "$tools/versions.txt"
cat "$tools/versions.txt"
