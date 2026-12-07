#!/usr/bin/env bash
# SITE side (no internet): verify the bundle, push its images into the site
# registry, and install or upgrade Voltrus SCADA with Helm.
#   install.sh <site-registry> <values.yaml> [release] [namespace]
# e.g. install.sh registry.site.local:5000 site-values.yaml voltrus voltrus
# Images land at <site-registry>/<repository path:tag> (images.txt), the same
# path as at the vendor without its registry host; the values file names them.
# With GitOps, skip the Helm step: push the images, then commit the new tag in
# the site Git repository (Argo CD does the rest).
# Docker Compose (compose/ in the bundle): SKIP_HELM=1 install.sh <site-registry> -
# pushes the images only; then set VOLTRUS_IMAGE=<site-registry>/<path>@<digest>
# (printed below) in compose/.env and start or upgrade as in compose/README.md.
set -euo pipefail
REG=${1:?usage: install.sh <site-registry> <values.yaml> [release] [namespace]}
VALUES=$(realpath "${2:?values file}")
REL=${3:-voltrus} NS=${4:-voltrus}
cd "$(dirname "$0")"
echo "1/3 verify checksums"; sha256sum --quiet -c SHA256SUMS
echo "2/3 push images to $REG"
while read -r name path digest; do
  crane push ${CRANE_INSECURE:+--insecure} "images/$name" "$REG/$path" >/dev/null
  got=$(crane digest ${CRANE_INSECURE:+--insecure} "$REG/$path")
  [ "$got" = "$digest" ] || { echo "digest mismatch for $path: $got != $digest" >&2; exit 1; }
  echo "  $REG/$path@$digest"
done < images.txt
[ "${SKIP_HELM:-0}" = 1 ] && { echo "3/3 skipped (SKIP_HELM=1)"; exit 0; }
echo "3/3 helm upgrade --install $REL"
helm ${KUBE_CONTEXT:+--kube-context "$KUBE_CONTEXT"} upgrade --install "$REL" voltrus-scada-*.tgz -n "$NS" --create-namespace -f "$VALUES" --wait --timeout 10m
