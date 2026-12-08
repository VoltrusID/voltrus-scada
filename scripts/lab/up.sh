#!/usr/bin/env bash
# Lab: local registry voltrus-lab-registry + kind cluster voltrus-lab that pulls
# every upstream registry through it (as an air-gapped site pulls through its
# own registry). Idempotent. Never touches other clusters.
set -euo pipefail
cd "$(dirname "$0")"
source ./lib.sh

docker network inspect $NET >/dev/null 2>&1 || docker network create --label voltrus-lab=1 $NET >/dev/null
if ! docker inspect $REG >/dev/null 2>&1; then
  docker run -d --name $REG --label voltrus-lab=1 --restart unless-stopped --network $NET \
    -p 127.0.0.1:$REG_PORT:5000 -v voltrus-lab-registry-data:/var/lib/registry "$REG_IMAGE" >/dev/null
fi
docker start $REG >/dev/null

if ! kind get clusters 2>/dev/null | grep -qx $CLUSTER; then
  KIND_EXPERIMENTAL_DOCKER_NETWORK=$NET kind create cluster --config kind-cluster.yaml --wait 120s
fi

# <upstream>/<path> is pulled from voltrus-lab-registry:5000/<upstream>/<path>.
for node in $(kind get nodes --name $CLUSTER); do
  for up in docker.io quay.io registry.k8s.io ghcr.io public.ecr.aws; do
    d=/etc/containerd/certs.d/$up
    docker exec "$node" mkdir -p "$d"
    printf '[host."http://%s:5000/v2/%s"]\n  capabilities = ["pull", "resolve"]\n  override_path = true\n' $REG $up \
      | docker exec -i "$node" tee "$d/hosts.toml" >/dev/null
  done
  docker exec "$node" mkdir -p /etc/containerd/certs.d/$REG:5000
  printf '[host."http://%s:5000"]\n  capabilities = ["pull", "resolve"]\n' $REG \
    | docker exec -i "$node" tee /etc/containerd/certs.d/$REG:5000/hosts.toml >/dev/null
done
echo "cluster $CLUSTER up (context $KCTX); registry localhost:$REG_PORT (in cluster: $REG:5000)"
