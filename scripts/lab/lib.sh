# Shared settings for the lab scripts. Everything the lab creates is named or
# labelled voltrus-lab so it can be found and removed (down.sh).
CLUSTER=voltrus-lab
NET=voltrus-lab-net
REG=voltrus-lab-registry
REG_PORT=5011                       # host side: localhost:5011
REG_IMAGE=${REG_IMAGE:-registry:2.8.3}
NS=${NS:-voltrus}
KCTX=kind-$CLUSTER
k() { kubectl --context "$KCTX" "$@"; }
