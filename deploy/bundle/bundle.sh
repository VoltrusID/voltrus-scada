#!/usr/bin/env bash
# CONNECTED side: build the offline bundle for an air-gapped site.
#   bundle.sh <out-dir> <image-ref>...
# e.g. bundle.sh ./voltrus-bundle ghcr.io/voltrusid/scada:0.56.0 docker.io/bitnami/kubectl:1.33
# Writes:
#   images/<name>/      one OCI image layout per image (crane pull --format oci keeps
#                       the layers' media types; a docker-archive tarball does not)
#   images.txt          per image: directory, repository path:tag (no registry host),
#                       and the digest it will have in the site registry (pin it in values)
#   voltrus-scada-<v>.tgz   the Helm chart;  upgrade-pair.sh;  install.sh
#   compose/            the Docker Compose files (deploy/compose: single node,
#                       pair, two-host pair, their upgrade-pair.sh); bundle the
#                       router image too for a pair (caddy:2.10-alpine)
#   SHA256SUMS          checksums of everything above
# Carry the directory across the air gap (USB, data diode, approved transfer),
# then run install.sh at the site. Needs crane and helm on both sides.
set -euo pipefail
OUT=${1:?usage: bundle.sh <out-dir> <image-ref>...}; shift
[ $# -gt 0 ] || { echo "name at least one image" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
CHART=$HERE/../helm/voltrus-scada
mkdir -p "$OUT/images"
: > "$OUT/images.txt"
for ref in "$@"; do
  # repository path and tag without the registry host: ghcr.io/voltrusid/x:1 -> voltrusid/x:1
  first=${ref%%/*}
  case $first in *.*|*:*|localhost) path=${ref#*/} ;; *) path=$ref ;; esac
  name=$(printf '%s' "$path" | sed 's#[/:@]#_#g')
  echo "pull $ref"
  crane pull ${CRANE_INSECURE:+--insecure} --format oci --platform linux/amd64 "$ref" "$OUT/images/$name"
  # The digest the site registry will report: the OCI manifest in the layout.
  # (A Docker-format source gets a new digest when stored as OCI; deploy by
  # this one.)
  digest=$(grep -o '"digest": *"sha256:[0-9a-f]*"' "$OUT/images/$name/index.json" | head -1 | grep -o 'sha256:[0-9a-f]*')
  printf '%s %s %s\n' "$name" "$path" "$digest" >> "$OUT/images.txt"
done
helm package -d "$OUT" "$CHART" >/dev/null
cp "$CHART/upgrade-pair.sh" "$HERE/install.sh" "$OUT/"
rm -rf "$OUT/compose" && cp -r "$HERE/../compose" "$OUT/compose" && rm -f "$OUT/compose/.env"
(cd "$OUT" && find . -type f ! -name SHA256SUMS | sort | xargs sha256sum > SHA256SUMS)
echo "bundle: $OUT ($(du -sh "$OUT" | cut -f1), $(wc -l < "$OUT/images.txt") image(s))"
