#!/usr/bin/env bash
# The Mac App Store package, from the app bundle of bundle-macos.sh (same
# binaries: the console notices the App Sandbox at run time, src/sandbox.rs).
#
#   BUNDLE_ID=… native/scripts/build-mas.sh sandbox <app> <out dir>             # ad hoc, to try the sandboxed app on this Mac
#   BUNDLE_ID=… MAS_PROFILE=… native/scripts/build-mas.sh package <app> <out dir> [--upload]
#
# `package` needs the "Apple Distribution" and "3rd Party Mac Developer
# Installer" identities in the keychain, a MAC_APP_STORE profile for BUNDLE_ID
# and, to validate or upload, ASC_KEY_ID and ASC_ISSUER_ID (altool reads
# ~/.appstoreconnect/private_keys/AuthKey_<id>.p8). BUILD_NUMBER defaults to
# the Unix time.
set -euo pipefail

native="$(cd "$(dirname "$0")/.." && pwd)"
usage="usage: $0 sandbox|package <app> <out dir> [--upload]"
mode="${1:?$usage}"
source_app="${2:?$usage}"
out="${3:?$usage}"
flag="${4:-}"
[[ "$mode" == sandbox || "$mode" == package ]] || { echo "$usage" >&2; exit 1; }
[[ -z "$flag" || "$flag" == --upload ]] || { echo "$usage" >&2; exit 1; }
: "${BUNDLE_ID:?BUNDLE_ID is not set}"
[[ -f "$source_app/Contents/MacOS/voltrus" ]] || { echo "$source_app has no bundled server (bundle-macos.sh with SERVER=)" >&2; exit 1; }

identity() { # SHA-1 of the first valid identity whose name contains $1 ($2: optional -p policy)
  security find-identity -v ${2:+-p "$2"} | awk -v n="$1" 'index($0, n) { print $2; exit }'
}
identity_name() { # its full name (productbuild wants a name, not a hash)
  security find-identity -v | awk -F'"' -v n="$1" 'index($0, n) { print $2; exit }'
}

mkdir -p "$out"
# Its store name, also so it can sit beside a direct download in /Applications.
app="$out/Voltrus SCADA Studio.app"
rm -rf "$app"
ditto "$source_app" "$app"
plist="$app/Contents/Info.plist"
put() { # key type value: set, or add when missing
  /usr/libexec/PlistBuddy -c "Set :$1 $3" "$plist" 2>/dev/null \
    || /usr/libexec/PlistBuddy -c "Add :$1 $2 $3" "$plist"
}
put CFBundleIdentifier string "$BUNDLE_ID"
put CFBundleName string "Voltrus SCADA Studio"
put CFBundleDisplayName string "Voltrus SCADA Studio"
put LSApplicationCategoryType string public.app-category.developer-tools
put CFBundleVersion string "${BUILD_NUMBER:-$(date +%s)}"
put ITSAppUsesNonExemptEncryption bool false
# The store build has no Connect sign-in; claiming the scheme would take its
# redirect away from a direct download on the same Mac.
/usr/libexec/PlistBuddy -c "Delete :CFBundleURLTypes" "$plist"

ent="$out/entitlements.plist"
cp "$native/packaging/entitlements.mas.plist" "$ent"
sign=(--force --options runtime)
if [[ "$mode" == package ]]; then
  : "${MAS_PROFILE:?MAS_PROFILE must point to a MAC_APP_STORE profile for $BUNDLE_ID}"
  app_id="$(identity "Apple Distribution" codesigning)"
  pkg_id="$(identity_name "3rd Party Mac Developer Installer")"
  [[ -n "$app_id" && -n "$pkg_id" ]] || { echo "Apple Distribution / Mac Installer identity missing" >&2; exit 1; }
  security cms -D -i "$MAS_PROFILE" > "$out/profile.plist"
  aid="$(/usr/libexec/PlistBuddy -c "Print :Entitlements:com.apple.application-identifier" "$out/profile.plist")"
  team="$(/usr/libexec/PlistBuddy -c "Print :Entitlements:com.apple.developer.team-identifier" "$out/profile.plist")"
  [[ "$aid" == "$team.$BUNDLE_ID" ]] || { echo "the profile is for $aid, expected $team.$BUNDLE_ID" >&2; exit 1; }
  /usr/libexec/PlistBuddy -c "Add :com.apple.application-identifier string $aid" "$ent"
  /usr/libexec/PlistBuddy -c "Add :com.apple.developer.team-identifier string $team" "$ent"
  cp "$MAS_PROFILE" "$app/Contents/embedded.provisionprofile"
  sign+=(--timestamp --sign "$app_id")
else
  sign+=(--sign -)
fi
xattr -cr "$app"
codesign "${sign[@]}" --identifier "$BUNDLE_ID.server" \
  --entitlements "$native/packaging/entitlements.mas-server.plist" "$app/Contents/MacOS/voltrus"
codesign "${sign[@]}" --entitlements "$ent" "$app"
codesign --verify --deep --strict --verbose=2 "$app"
[[ "$mode" == package ]] || { echo "==> $app (sandboxed, ad hoc)"; exit 0; }

version="$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$plist")"
pkg="$out/VoltrusSCADAStudio-$version.pkg"
productbuild --component "$app" /Applications --sign "$pkg_id" "$pkg"
echo "==> $pkg"
if [[ "$flag" == --upload ]]; then
  xcrun altool --upload-app --type macos --file "$pkg" --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
elif [[ -n "${ASC_KEY_ID:-}" ]]; then
  xcrun altool --validate-app --type macos --file "$pkg" --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
fi
