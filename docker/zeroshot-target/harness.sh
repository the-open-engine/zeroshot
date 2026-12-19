#!/bin/sh
set -eu

# Project toolchains may change PATH; the harness keeps its image-owned interpreter.
name=${0##*/}
# Operator login shares only the dedicated target cache. Workers have private homes.
if [ "$name" = codex ] && [ -d /var/lib/zeroshot/chatgpt ] && [ -z "${ZEROSHOT_TARGET_BOOTSTRAP_KEY:-}" ]; then
  case "${1:-}" in
    login | logout) export CODEX_HOME=/var/lib/zeroshot/chatgpt ;;
  esac
fi
case "$name" in
  codex | copilot | pi)
    exec /opt/zeroshot/bin/node "/opt/zeroshot/harness/bin/$name" "$@"
    ;;
  claude)
    exec /opt/zeroshot/harness/bin/claude "$@"
    ;;
  *)
    echo "unknown Zeroshot harness: $name" >&2
    exit 64
    ;;
esac
