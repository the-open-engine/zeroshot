# Native CLI and engine

[CLI and targets](src/native_v2_cli/AGENTS.md) · [Harness adapters](src/harnesses/AGENTS.md) ·
[Git and forge delivery](src/native_v2_delivery/AGENTS.md) · [Active Memory](src/active_memory/AGENTS.md)

For run startup, follow the [local](src/native_v2_local.rs), [named target](src/native_v2_target.rs)
or [Platform](src/native_v2_platform.rs) entry point. Rust owns the CLI and engine. Keep retired
Node.js commands, state migrations and compatibility aliases out of the product.

## Graphs and execution

- [Admission](src/native_v2_admission/) expands saved profiles from one authorized snapshot. Freeze
  the expanded graph for execution and recovery. Keep references in the saved profile. Put changes
  to wire types and static proofs in the [protocol crates](../crates/AGENTS.md). For worker
  selection and required fields, use the [node binding reference](../docs/reference/runtime-plan.md#node-bindings).
- The [reducer](src/full_v1_reducer/) decides from observed history. Preserve unknown outcomes
  until a guard can decide. A loop starts each round with fresh control facts. Map `maxItems`
  limits concurrent bodies. Promote a collection only when every item wrote the field. Check
  changes against the [graph contract](../docs/reference/cluster/graph.md) and
  [reducer boundary tests](tests/full_v1_reducer_boundaries/).
- Preserve saved profiles, explicit runtimes and session scopes when changing template defaults.
  For `software-change`, see how [independent reviewers use `reviewContext`](src/native_v2_templates.rs)
  and check the [repair loop](src/native_v2_templates/tests/continuity.rs).
- Workers and verifiers share a checkout. [Workspace setup and teardown](src/native_v2_portable_controller/environment_hooks/)
  belong to the run. Keep connection secrets scoped to the hook or node that requested them.
  [Environment contract](../docs/guides/runtime-environments.md)

## Storage, recovery and inspection

- The [ledger](src/v2_run_ledger/) owns cursor order, `recordedAt` and storage limits. Preserve
  producer log timestamps. Readers must handle older ledgers. Read-only inspection must not create
  a controller or mutate a run. Keep the primary graph outcome distinct from final settlement and delivery.
- The logical `runId` survives continuation. A `partId` selects one physical ledger. Advance
  the head only on a committed, reciprocal handoff. Use the [history and lineage services](src/native_v2_observability/)
  for status, CLI and UI so rewound branches and imported events are counted correctly.
- [Checkpoint restore](src/native_v2_checkpoints/) must respect the selected entry, admitted
  graph, workspace policy and source revision. Keep the current files unless the caller requests
  discard. Re-admit a replacement runtime before restoring. [Recovery semantics](../docs/guides/observe-and-control.md#restart-or-resume-a-failed-run)
- [File inputs, publication and cleanup](src/native_v2_files/) use host-authorized roots and
  typed references. Preserve link rejection, ownership and atomic publication. A target path never
  falls back to a checkout. [File contract](../docs/reference/target-files.md)
- [Execution](src/execution/) owns OS process cleanup. [The supervisor](src/native_v2_supervisor/)
  settles durable output and cancellation before releasing resources. Preserve the original failure
  and represent incomplete output or usage explicitly. [Process cleanup](../docs/reference/execution.md#process-cleanup)

## Rust changes

Use request structs to stay within the four-parameter [Clippy limit](../clippy.toml).
Put test bodies in `tests/`, `tests.rs`, `*_tests.rs` or `*-tests.rs`. For private-state fixtures
use a canonical temporary root. For Unix executables use `write_executable`. For Python test doubles
use `python3_script`. Both are in the [testkit helpers](../crates/openengine-cluster-testkit/src/fixture.rs).

The checkpoint tests read the `restic` executable beside Cargo's debug `zeroshot`. Copy it from
the [Zeroshot release archive](https://github.com/the-open-engine/zeroshot/releases/latest) for
your platform into `target/debug/` (or `$CARGO_TARGET_DIR/debug/`) and give it execute permission.
Run the [native workspace checks](../CONTRIBUTING.md#validation) on Linux or macOS. Windows has
no supported local test runner. UI service changes also need the [feature-enabled checks](../ui/README.md#verification).

## Resource resolution

Resolve `--task-from` through the [shared resource projection](src/native_v2_review/resource.rs).
Select the connection by installation, freeze the PR comparison in the source and authorize each
write at its destination. Local, direct and embedded targets use the same graph fields and adapters.
[Supported inputs and connection fields](../docs/guides/issue-trackers.md)
