#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
image=${1:?Supply a local Zeroshot target Docker image ID or tag}
lab=$(mktemp -d)
trap 'rm -rf -- "$lab"' EXIT
ZEROSHOT_MCP_FIXTURE_OUTPUT="$lab/rendered.json" cargo test --locked -p zeroshot --lib --features workspace \
  harnesses::mcp::tests::export_mcp_conformance_inputs -- --ignored --exact >&2
test -s "$lab/rendered.json"
cp checks.py app.py rpc.py run.py native.py fixture.cjs "$lab/"
docker run --pull=never --rm --network=none --user "$(id -u):$(id -g)" -v "$lab:/lab" -w /lab -e HOME=/lab/empty --entrypoint /bin/bash "$image" -ec '
  mkdir -p empty capture
  node fixture.cjs &
  fixture=$!
  trap "kill $fixture" EXIT
  python3 -u checks.py
' >&2
cat "$lab/results.json"
