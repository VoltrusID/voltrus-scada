#!/usr/bin/env bash
# Remove everything the lab created: the kind cluster voltrus-lab, the registry
# container voltrus-lab-registry, its volume and network, and voltrus-lab-*
# images. Nothing else.
set -uo pipefail
cd "$(dirname "$0")"; source ./lib.sh
kind get clusters 2>/dev/null | grep -qx $CLUSTER && kind delete cluster --name $CLUSTER
docker rm -f $REG voltrus-lab-git voltrus-lab-pg 2>/dev/null
docker volume rm voltrus-lab-registry-data 2>/dev/null
docker network rm $NET 2>/dev/null
for img in $(docker images -q --filter label=voltrus-lab=1 | sort -u); do docker rmi -f "$img"; done
echo "voltrus-lab removed"
