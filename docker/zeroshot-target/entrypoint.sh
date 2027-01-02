#!/bin/sh
set -eu

# Older target images must reject coordinator arguments before accepting any work
# with the coordinator's Kubernetes credentials.
if [ "${1:-}" = --kubernetes-coordinator ]; then
  shift
  if [ "${1:-}" != target ] || [ "${2:-}" != serve ] || [ ! -r "${ZEROSHOT_KUBERNETES_CONFIG:-}" ]; then
    echo "Kubernetes coordinator requires target serve and a readable configuration" >&2
    exit 1
  fi
fi

# Some PVC provisioners create a world-writable volume root. A worker must not
# be able to rename the operator's private login directory or replace it with a link.
if [ "${1:-}" = target ] && [ "${2:-}" = serve ] &&
  { [ -z "${ZEROSHOT_TARGET_BOOTSTRAP_KEY:-}" ] || [ "${ZEROSHOT_KUBERNETES_WORKER:-}" = 1 ]; }; then
  [ "$(stat -c %u /var/lib/zeroshot)" = 0 ] || exit 1
  chmod 0711 /var/lib/zeroshot
  # A registration must never run tasks under the image's root account.
  outbound=false
  contained=false
  for option in "$@"; do
    case "$option" in
      --connect|--connect=*) outbound=true ;;
      --contained) contained=true ;;
    esac
  done
  if [ "$outbound" = true ] && [ "$contained" = false ]; then
    set -- "$@" --contained
  fi
fi

if [ -n "${ZEROSHOT_TARGET_BOOTSTRAP_KEY:-}" ]; then
  previous_umask=$(umask)
  umask 077
  bootstrap_file=$(mktemp /tmp/zeroshot-target-bootstrap.XXXXXX)
  trap 'rm -f "${bootstrap_file}"' EXIT HUP INT TERM
  printf '%s' "${ZEROSHOT_TARGET_BOOTSTRAP_KEY}" > "${bootstrap_file}"
  chmod 0600 "${bootstrap_file}"
  umask "${previous_umask}"
  unset ZEROSHOT_TARGET_BOOTSTRAP_KEY
  set -- "$@" --bootstrap-key-file "${bootstrap_file}"
fi

exec /usr/local/bin/zeroshot "$@"
