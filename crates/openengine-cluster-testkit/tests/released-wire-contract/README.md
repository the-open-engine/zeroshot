# Released wire-contract control

This Cargo workspace tests current client, protocol and server crates against Zeroshot v17.1.1 and
revisions of `main` before workspace support and before selected request values. The [manifest](Cargo.toml)
records the full commits. Its separate lockfile keeps released dependencies out of the product
workspace. Run the controls from the repository root without provider credentials.

```sh
cargo test --locked --manifest-path crates/openengine-cluster-testkit/tests/released-wire-contract/Cargo.toml --target-dir target/wire-contract/released --jobs 1
```

The tests exercise NDJSON and WebSocket initialization in both directions. Incompatible clients
and targets must refuse initialization. V5 public readers reject legacy physical selectors and
observations; released readers reject the new shapes. Frozen legacy continuation fixtures retain
their original identity as storage evidence. Native storage-specific decoder tests cover reading
that evidence without making it a public wire alias.

The [protocol observation suite](../../../openengine-cluster-protocol/tests/native_v2_observation/wire_contract.rs)
runs these controls alongside the current runtime and HTTP wire tests. It builds `current` and
`released` separately below `CARGO_TARGET_DIR/wire-contract`. Run the native suite locally on
Linux or macOS as described in the [workspace Rust checks](../../../../zeroshot/AGENTS.md#rust-changes).
