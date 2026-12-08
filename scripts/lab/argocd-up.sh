#!/usr/bin/env bash
# Lab: install Argo CD into voltrus-lab from an offline bundle, as an air-gapped
# site would: push its OCI image layouts into the site registry (the cluster
# pulls quay.io/... and public.ecr.aws/... through it) and apply the pinned
# manifest. ARGO_BUNDLE is a directory with
#   images/quay.io_argoproj_argocd_<v>/  images/public.ecr.aws_docker_library_redis_<v>/  argocd.yaml
# (the lab used the grid control-centre lab's bundle: Argo CD v3.6.4, no dex,
# notifications or ApplicationSets, server on NodePort 30443, Git polled every 30 s).
set -euo pipefail
cd "$(dirname "$0")"; source ./lib.sh
B=${ARGO_BUNDLE:?set ARGO_BUNDLE to the Argo CD bundle directory}
for d in "$B"/images/quay.io_argoproj_argocd_* "$B"/images/public.ecr.aws_docker_library_redis_*; do
  name=$(basename "$d")
  case $name in
    quay.io_argoproj_argocd_*) ref=quay.io/argoproj/argocd:${name#quay.io_argoproj_argocd_} ;;
    public.ecr.aws_docker_library_redis_*) ref=public.ecr.aws/docker/library/redis:${name#public.ecr.aws_docker_library_redis_} ;;
  esac
  crane push --insecure "$d" "localhost:$REG_PORT/$ref" >/dev/null && echo "pushed $ref"
done
k create namespace argocd --dry-run=client -o yaml | k apply -f - >/dev/null
k -n argocd apply --server-side -f "$B/argocd.yaml" >/dev/null
k -n argocd rollout status deploy/argocd-repo-server --timeout=300s
k -n argocd rollout status statefulset/argocd-application-controller --timeout=300s
