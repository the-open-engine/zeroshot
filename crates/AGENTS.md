# Cluster protocol and conformance

[Rust protocol types](openengine-cluster-protocol/src/) own the wire contract. Keep transport
framing in the [client](openengine-cluster-client/src/) and [server](openengine-cluster-server/src/).
Resolve external worker bindings through the server registry. Advertise a capability only when
the host implements it. Preserve explicit version refusal before incompatible peers can submit
or observe a run.

Change the Rust types and [testkit fixtures](openengine-cluster-testkit/src/) first.
Regenerate `protocol/openengine-cluster/v1/` and the Cluster API reference from the repository root.
Generate request examples through the public DTOs so hand-authored JSON cannot bypass wire validation.

```sh
cargo run -p openengine-cluster-testkit --bin generate-cluster-protocol -- --write
npm run protocol:check
```

For wire compatibility, exercise both directions with the
[released-reader fixture](openengine-cluster-testkit/tests/released-wire-contract/README.md).
Retain historical fixtures. For graph changes, compare [static verification](../docs/reference/cluster/graph.md#production-full-graph-verification)
with [runtime reduction](../zeroshot/AGENTS.md#graphs-and-execution). For watch and reconnect,
check cursor order, bounded reads and explicit loss against the [watch contract](../docs/reference/cluster/watch.md).
Follow the [workspace Rust conventions](../zeroshot/AGENTS.md#rust-changes) for API and test changes.

Hosted Runs v5 uses OECP and hosted-runs v5 with discovery envelope v6: the former v5
discovery admitted v4 HTTP writes before negotiation. Keep version-specific write routes and reject
obsolete URLs before side effects. Preserve storage readers independently of strict public DTOs.
Keep established connection admission usable during compatible reinitialization; failed or
incompatible negotiation revokes it. Cover independent typed clients sharing a transport.
Bind inbox details to the requested run and explicit question before dispatching an answer; resolve
an omitted question only once. Validate subscription receipts against their contract: logs echo the run, while attach echoes
the run and execution. Enforce the execution filter on every received log event.
