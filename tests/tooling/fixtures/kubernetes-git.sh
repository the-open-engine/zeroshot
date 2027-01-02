#!/bin/sh
# Serve a disposable Git repository over HTTPS inside a test pod.
set -eu
mkdir /tmp/public
cd /tmp/public
git init --quiet --bare --initial-branch=main fixture.git
export GIT_DIR=fixture.git
blob=$(printf 'fixture\n' | git hash-object -w --stdin)
tree=$(printf '100644 blob %s\thello\n' "$blob" | git mktree)
revision=$(git -c user.email=fixture@example.invalid -c user.name=Fixture commit-tree "$tree" -m fixture)
git update-ref refs/heads/main "$revision"
git update-server-info
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=fixture \
  -addext "subjectAltName=IP:$(hostname -i | cut -d' ' -f1)" \
  -out /tmp/fixture.crt -keyout /tmp/fixture.key 2>/dev/null
echo "$revision" > /tmp/revision
exec python3 - <<'PY'
import http.server
import signal
import ssl
import sys

signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
server = http.server.ThreadingHTTPServer(("", 8443), http.server.SimpleHTTPRequestHandler)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain("/tmp/fixture.crt", "/tmp/fixture.key")
server.socket = context.wrap_socket(server.socket, server_side=True)
server.serve_forever()
PY
