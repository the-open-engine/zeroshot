# Native MCP conformance

Run `npm run test:mcp -- IMAGE` from the repository root with a local Linux target image containing the versions in [checks.py](checks.py). Docker never pulls the image. The script builds the Rust test fixture, runs the actual CLIs in a network-disabled container, prints sanitized JSON and removes its temporary homes.

The Rust renderers supply the server settings and tool selections. Only the fixture replaces their HTTPS origin with a loopback HTTP origin. A local proxy checks the synthetic handle, substitutes an upstream credential and forwards requests to two MCP endpoints. One uses JSON and the other uses event streams. Scripted model responses request an allowed tool and an excluded tool. The checks inspect model requests, upstream calls and a fresh nonce in the returned tool result. They also narrow the selection during native resume while the server adds a tool.

Every CLI also runs against a synthetic user profile with two existing servers. The local cases check that only selected servers receive discovery calls, narrower selections survive resume, and user definitions stay intact. Pi starts with an expired synthetic login and a read-only default tool set. Its native extension must rotate the saved refresh token through a loopback OAuth endpoint without loading an unrelated extension's server or enabling shell tools.

Postmortem cases start and resume with those user profiles. They check that neither configured server is contacted or visible to the model and that Pi leaves the saved grant untouched.

The startup cases return 401 and 503 after the fixture has supplied a valid binding. They record whether the client contacts the model and verify that unavailable tools stay out of the catalog. Only Codex treats this server as required. The host must check grants and tool availability before launching any of the five clients.

The drivers replace model services and exercise native transports independently of Platform. Permission controls and the agent binding projection also have Rust tests in `zeroshot/src/harnesses/mcp/tests.rs`. Live models, real provider OAuth, OS keyrings, the deployed proxy and its CA require separate release checks.
