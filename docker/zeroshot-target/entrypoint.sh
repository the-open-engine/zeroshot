#!/bin/sh
set -eu

# Some PVC provisioners create a world-writable volume root. A worker must not
# be able to rename the operator's private login directory or replace it with a link.
if [ "${1:-}" = target ] && [ "${2:-}" = serve ] && [ -z "${ZEROSHOT_TARGET_BOOTSTRAP_KEY:-}" ]; then
  [ "$(stat -c %u /var/lib/zeroshot)" = 0 ] || exit 1
  chmod 0711 /var/lib/zeroshot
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
