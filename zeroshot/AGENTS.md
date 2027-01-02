# Native CLI and engine

[CLI and targets](src/native_v2_cli/AGENTS.md) · [Harness adapters](src/harnesses/AGENTS.md) ·
[Git and forge delivery](src/native_v2_delivery/AGENTS.md) · [Active Memory](src/active_memory/AGENTS.md)

For run startup, follow the [local](src/native_v2_local.rs), [named target](src/native_v2_target.rs)
or [Platform](src/native_v2_platform.rs) entry point. Rust owns the CLI and engine. Keep retired
Node.js commands, state migrations and compatibility aliases out of the product.

- Resolve keyed replays before checking the target's configured attempt limit. Serialize new
  admissions and continuations under the [controller turn](src/native_v2_platform/admission.rs).
  Scope workspace leases, proxy state and cleanup to the physical attempt.

## Graphs and execution

- [Admission](src/native_v2_admission/) expands saved profiles from one authorized snapshot. Freeze
  the expanded graph for execution and recovery. Keep references in the saved profile. Put changes
  to wire types and static proofs in the [protocol crates](../crates/AGENTS.md). For worker
  selection and required fields, use the [node binding reference](../docs/reference/runtime-plan.md#node-bindings).
- Allow reusable host-only profiles in both CLI validation and [workspace authoring](src/workspace.rs).
  Enforce the selected host's capabilities separately at execution admission.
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
- Public `runId` is the original admission identity. Physical selectors and child aliases are
  private. Advance the head only on a committed, reciprocal handoff. Use the [history and lineage services](src/native_v2_observability/)
  for status, CLI and UI so rewound branches and imported events are counted correctly.
- [Checkpoint restore](src/native_v2_checkpoints/) must respect the selected entry, admitted
  graph, workspace policy and source revision. Keep the current files unless the caller requests
  discard. Re-admit a replacement runtime before restoring. [Recovery semantics](../docs/guides/observe-and-control.md#restart-or-resume-a-failed-run)
- [File inputs, publication and cleanup](src/native_v2_files/) use host-authorized roots and
  typed references. Preserve link rejection, ownership and atomic publication. A target path never
  falls back to a checkout. [File contract](../docs/reference/target-files.md)
  A v5 publication proves retained file ownership, not completed legacy-owner binding. Verify and
  persist that mapping separately; publication reads must survive independent ledger retirement.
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

Gate tests and helpers that require successful hosted worker identities or workspace ownership transfer
on Linux, including checkout preparation before any test process bypass. Keep portable validation,
storage reconciliation and non-Linux refusal checks enabled. Follow the
[native validation privilege model](../CONTRIBUTING.md#validation).

## Resource resolution

Filter GitHub standalone bot PR comments only in the [feedback adapter](src/source_code/adapters/core/github/feedback.rs),
using API actor type `Bot`. Preserve submitted reviews, inline conversations and `User` permission
checks. [Delivery feedback](../docs/reference/execution.md#delivery-feedback) documents the trade-off.

Resolve `--task-from` through the [shared resource projection](src/native_v2_review/resource.rs).
Select the connection by installation, freeze the PR comparison in the source and authorize each
write at its destination. Local, direct and embedded targets use the same graph fields and adapters.
[Supported inputs and connection fields](../docs/guides/issue-trackers.md)

## Hosted Runs v5

- Close watch/log histories with `HISTORY_RESET` only when a delivered position was removed,
  including a nonterminal old source. Refresh replay bounds and continue after surviving positions.
  Consumers reload derived state instead of retrying the old cursor; reserve `SOURCE_UNAVAILABLE`
  for read failures. Keep retained-position reconnects valid and discarded positions refused.
- Use the trusted hosted admission origin and attested continuation APIs for gateway-proven public
  identity and acceptance. Keep task/file ownership private; public JSON cannot override these facts.
  Installed hosts use [`ProductionTargetControllerFactory::submit_hosted_with_origin`](src/native_v2_hosting.rs)
  so ordinary credential resolution and file freezing preserve the original public identity.
  Compose its authority with `factory.target_authority()` and obtain the controller from that
  authority so private diagnostic reads share the factory's store and existing access checks.
  Mount exact-task OECP on `new_private`; its authenticated adapter must keep task capabilities
  separate from public lineage resolution, which rejects private task IDs as run aliases.
- Freeze accepted JSON, trusted actor and time together, separately from worker file hydration.
  Carry private accepted context through restored allocation and commit it with the answer vector.
  Retain storage-specific readers for older ledgers; missing attribution stays unknown.
  Keep finite JSON numbers exact across transport and SQLite round-trips; compare retries exactly.
  Mark legacy hydrated filepath answers unavailable when their original selections cannot be proven.
  Reclaim confirmed answer uploads, including retained-answer conflicts, using retained R/Q
  declarations, independently of worker pins. Verify removal with `read_pin` and a readable
  pre-submission control; `pin_exists` rejects even an existing temporary upload.
  Prepare live-answer file authority for filepath leaves in nested records and arrays, even when
  the launch input has no files.
- Resolve omitted failed-run recovery at the public authority under its control turn. Select the
  newest eligible surviving entry checkpoint, or require explicit restart when none survives.
- Before dispatching a runtime replacement, persist its authorized prospective connection names.
  Reconcile uncertain acknowledgements against the target's admitted requirements before comparing
  recovery grants; never trust unrecorded fields. Keep source authority immutable under the original R.
- Carry the original identity and author-facing input through trusted controller re-admission.
  Retain that verified identity with cached runtime failures so public status can survive unreadable
  storage. Select the committed current execution without reopening ledgers; keep history checks strict.
  The private version-specific first-frame stop can queue while stalled; public OECP requires initialization.
  Box suspended recovery at the live-answer boundary to preserve the portable 1 MiB stack budget.
- Serve one surviving history with opaque run/definition positions. Never rewrite authored JSON
  to hide similarly named fields. Refuse ambiguous historical cuts rather than guessing an append.
  List warnings for unreadable entries must not publish their directory IDs or raw storage errors.
  Controller deadlines and generated recovery help must not identify private execution records.
  Interpolate only generated command hints; preserve authored field names in validation errors.
  Seek vector reconnects through the vector index; use the steering index to deduplicate carried
  actions without decoding unrelated payloads before the requested position.

## Kubernetes execution

Keep pod creation, the worker channel and storage collection in
[`native_v2_kubernetes`](src/native_v2_kubernetes.rs) behind the target image feature.
The worker owns execution and workspace recovery. The coordinator mirrors durable facts
for observation and must never reconcile a remote runtime as a missing local engine.
Verify the [chart lifecycle](../charts/zeroshot-target/kubernetes.md) before changing
the worker entrypoint, claim layout or ownership checks.
