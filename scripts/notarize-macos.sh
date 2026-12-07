#!/usr/bin/env bash
# Notarise a signed macOS app bundle or bare binaries with Apple's notary
# service (App Store Connect API key), then staple what can be stapled.
#
#   scripts/notarize-macos.sh app <path/to/Name.app>
#   scripts/notarize-macos.sh bin <binary>...
#
# Reads ASC_KEY_ID, ASC_ISSUER_ID and ASC_KEY_PATH (scripts/ci-keychain.sh
# setup writes the key and ASC_KEY_PATH). A bundle is zipped, submitted,
# stapled and checked with `spctl -a -vv` and `stapler validate`. Bare
# binaries cannot carry a ticket: they are submitted in a zip, and Gatekeeper
# finds the ticket online on first run.
set -euo pipefail

kind="${1:?usage: $0 app <bundle> | bin <binary>...}"
shift
: "${ASC_KEY_ID:?}" "${ASC_ISSUER_ID:?}" "${ASC_KEY_PATH:?}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

submit() {
  xcrun notarytool submit "$1" --key "$ASC_KEY_PATH" --key-id "$ASC_KEY_ID" \
    --issuer "$ASC_ISSUER_ID" --wait --output-format json > "$work/result.json"
  cat "$work/result.json"
  status="$(plutil -extract status raw -o - "$work/result.json" 2>/dev/null || true)"
  if [ "$status" != "Accepted" ]; then
    id="$(plutil -extract id raw -o - "$work/result.json" 2>/dev/null || true)"
    [ -n "$id" ] && xcrun notarytool log "$id" --key "$ASC_KEY_PATH" --key-id "$ASC_KEY_ID" --issuer "$ASC_ISSUER_ID" || true
    echo "error: notarisation status: ${status:-unknown}" >&2
    exit 1
  fi
}

case "$kind" in
app)
  app="${1:?bundle path}"
  ditto -c -k --keepParent "$app" "$work/submit.zip"
  submit "$work/submit.zip"
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
  spctl -a -vv "$app"
  ;;
bin)
  [ $# -gt 0 ] || { echo "error: no binaries" >&2; exit 1; }
  mkdir "$work/bin"
  cp "$@" "$work/bin/"
  ditto -c -k "$work/bin" "$work/submit.zip"
  submit "$work/submit.zip"
  for binary in "$@"; do
    codesign --verify --strict --verbose=2 "$binary"
  done
  ;;
*)
  echo "usage: $0 app <bundle> | bin <binary>..." >&2
  exit 1
  ;;
esac
