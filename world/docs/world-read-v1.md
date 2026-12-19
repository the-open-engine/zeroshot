# Authorized World reads v1

World reads describe one complete **authorized view**, atomic incremental changes and optional
repository detail and execution-history pages. They do not describe authentication, writes or
storage. Hosts authenticate each request and authorize every row and reference before projecting
it. Local replay still uses local inputs without login, uploads or non-loopback requests.
Transcript discovery remains opt-in. This contract enables a host implementation; it does not
enable routes or advertise support on existing servers.

The portable Rust crate `zeroshot-world-contract` has no player, scanners, HTTP client or runtime.
It owns the native workspace records re-exported by `zeroshot_world_core::world::schema`, plus
`WorldRead`, `ViewCache`, `project_authorized` and page validation. The core re-exports the crate
as `zeroshot_world_core::read`. For a **fresh one-shot projection**, embedded hosts can pass a
checkpoint's state through Factory Feed v1's `workspaces` field into `snapshot_once`. This bridge
discards view identity and revision; live snapshot refreshes retain history by scope and cannot
implement checkpoint replacement or explicit removals. On any authorized view change, including
one with the same scope, dispose of downstream stores and caches (including saved startup previews)
before projecting a fresh scoped checkpoint. Live interoperability requires an explicit view-aware
replacement boundary, which this legacy bridge does not provide.

Snapshot v1 and Factory Feed v1 keep their existing readers, extension storage and wire versions.
Public snapshot export continues to remove workspace state and private activity.

The [generated JSON Schema](world-read-v1.schema.json) and
[TypeScript declarations](../web/src/generated/world-read-v1.ts) come from those Rust DTOs via
`cargo run --locked --manifest-path world/Cargo.toml -p zeroshot-world-core --example snapshot_contract`.
The [completed example](examples/world-read-v1/checkpoint.json),
[first change](examples/world-read-v1/change-1.json),
[second change](examples/world-read-v1/change-2.json) and
[independent full read](examples/world-read-v1/fresh.json) are generated from a synthetic typed model.
They include graph versions, execution/session/artifact/work removals and relation replacement.
No real account, transcript, filesystem path or credential is used to generate them.

## Discovery and HTTP binding

A supporting host explicitly adds a separate outer `extensions.world` field to native target
discovery. Existing hosted-run route objects stay frozen. An unsupported host omits this field.
Readers disable this feature on an absent or unrecognized `kind`; recognized but malformed
capabilities are errors. Released target readers ignore the new outer extension.

```json
{
  "world": {
    "kind": "world.read/v1",
    "view": "/world/v1/view",
    "changes": "/world/v1/changes",
    "repository": "/world/v1/repository",
    "executionHistory": "/world/v1/execution-history"
  }
}
```

Only `view` is required. All routes are GET, return `application/json`, and are origin-relative
paths on the discovery origin. Absolute URLs, `//`, backslashes, percent escapes, query strings,
fragments, dot segments and templates are rejected by `TargetWorldDiscovery::validate`.
Use that validation for manually constructed capabilities too. Clients encode query parameters
with their HTTP library. Authentication stays in the host adapter; credentials and route selection
never enter the renderer, snapshot, iframe messages or public exports. Do not follow redirects
to another origin with credentials. Authorized responses use `Cache-Control: private, no-store`.

- `view`: no cursor; returns `world.checkpoint/v1`.
- `changes`: `viewId` and `after` (checkpoint revision); returns one `world.changes/v1` from that
  exact revision to a later revision. An idle response may be HTTP 204; it does not advance state.
- `repository`: `viewId`, `revision`, `source`, `id`, optional `cursor` and `limit`;
  returns `world.repository/v1` for the selected repository.
- `executionHistory`: the same parameters selecting a run;
  returns `world.execution-history/v1` with execution rows authorized for that run.

`source` and `id` retain their original bytes. A server caps `limit` at 1,000 rows (default 100).
Each nonempty continuation token selects a bounded next page at the **same view and revision**,
resource kind and entity ID. The server authenticates the opaque token and binds these claims;
client-side cursor fields are not authority. A page's `next` is omitted at the end. End of pagination
and history completeness are independent: `coverage: partial` stays partial on the last page.
Examples show an [empty authorized history](examples/world-read-v1/history.json) and
[unsupported repository detail](examples/world-read-v1/repository.json).

## View and revision semantics

Every read envelope has `kind` and `data`. Its `position` contains a host-issued opaque `view.id`,
the authorized `scope` (ID and source set), and a nonnegative safe-integer `revision` up to
9,007,199,254,740,991. Source and scope metadata in one view identity remain stable.
Revisions only order this authorized view. They are unrelated to Git revisions, existing
`hostRevision`, ledger offsets and run-history provider tokens. Never compare or reuse them
across views.

The host rotates the view identity when the viewer, organization, grants or authorized source set
changes, including revoked access. A client immediately clears its cache on that transition and
requires a fresh checkpoint; it must not keep showing the previous viewer's rows while loading.
A server rechecks authorization for checkpoints, deltas and every detail page, even retained pages.
If it cannot retain an authorized revision or change sequence, it requires a new checkpoint.

A checkpoint replaces all prior state, including empty collections. Its scope must equal the
position's scope. Every collection has unique source/ID keys. Detail pages, execution run references
and cursors compare resource kind and source/ID keys; additive ID metadata does not change identity.
Labels and aliases never grant access.
A change applies atomically only when its view matches, `baseRevision` equals the cached revision,
and the new revision is greater. The host may coalesce changes across revision numbers provided the
base matches. Stale, duplicate and skipped changes are refused; `ViewCache` drops cached data and
requires a fresh checkpoint. It never merges a gap or silently retains revoked rows.

Each entity collection has `upsert` and `remove` arrays. An upsert replaces the **whole row**;
missing optional fields are removed. Removal of an absent ID is idempotent. Duplicate edits or an
upsert/removal of one ID in the same collection are invalid. Relations (`eligibility`,
`repositoryRelations`, `aliases`) replace their entire array when supplied; omission leaves them
unchanged and `[]` removes all. Explicit `null` is invalid for these arrays and the `extensions` map.
Workspace `extensions` replaces the entire extra map. `extensionObservations` replaces
its array when supplied; explicit `null` removes it, while omission retains it.
Graph versions are immutable: use a new graph ID for a changed graph and retain the old graph while
historical runs reference it. No repository deletion implies an execution parent or cascading
removal. Explicitly remove or revise affected rows and relations in the same atomic change.
Unresolved historical references do not invent edges; the existing native identity resolver applies.

`coverage` distinguishes complete, partial, unavailable, unsupported and redacted Git, history and
session evidence. Missing Git does not hide authorized runs. Absent history does not imply success
or complete replay. `capabilities` explicitly describes repository detail, execution history and
actions. `actions: false` means read-only; true is informational and never grants an action or
specifies a write route. Use independently discovered and authorized host action APIs.

## Projection and errors

`project_authorized` takes a source state, authorized scope and a per-kind/ID authorization predicate.
Deny sessions in that predicate unless session discovery was explicitly enabled. It filters rows
and references, drops unknown extension maps recursively, filesystem paths, artifact URLs and
session title/action/file text. Display labels, graph node names, state strings and timestamps must
already be authorized metadata; the projector is an allowlist, not a detector for arbitrary secrets
embedded in labels. A server may construct equivalent DTOs directly but must enforce the same
privacy boundary before generating deltas, retaining pages or serializing any response. Never send
raw credentials or transcript bodies, including in error messages or additive fields.

Use generic, non-enumerating HTTP errors:

| Status | Code | Reader behavior |
| --- | --- | --- |
| 400 | `INVALID_READ` | Correct malformed selectors; do not apply any data. |
| 401 | `UNAUTHENTICATED` | Clear view and detail caches; authenticate through the host. |
| 404 | `NOT_FOUND` | Missing and unauthorized entities are indistinguishable. |
| 409 | `CHECKPOINT_REQUIRED` | Clear view and detail caches; obtain a scoped checkpoint. |
| 501 | `UNSUPPORTED` | Disable the optional read; keep other authorized data usable. |
| 503 | `SOURCE_UNAVAILABLE` | Report unavailable evidence; do not infer empty or complete history. |

An error body is `{"code":"CHECKPOINT_REQUIRED"}` (with the corresponding code above). Never retry
an invalidated cursor as though it were a transient source failure. Validate received page identity
and all continuation claims before appending rows. Repository file paths are authorized relative
paths; local absolute paths and parent traversal are invalid.

## Verification

`cargo test --locked --manifest-path world/Cargo.toml` tests typed wire round trips, checkpoint/delta
convergence, removal and immutable-graph conflicts, scope invalidation, cursor binding, sentinel
redaction and the existing snapshot/feed integrations. The schema freshness test regenerates and
compares both the contract and synthetic sequence. Web tests consume that same sequence.

From the repository root run the protocol generator and compatibility controls:

```sh
cargo run --locked -p openengine-cluster-testkit --bin generate-cluster-protocol -- --write
npm run protocol:check
cargo test --locked -p openengine-cluster-protocol --test world_read
cargo test --locked --manifest-path crates/openengine-cluster-testkit/tests/released-wire-contract/Cargo.toml --jobs 1
```

The existing World CI matrix runs the complete workspace suite on Linux and the shared read
regressions before replay or smoke checks on Linux, macOS and Windows.

For an embedded Rust reader, apply the generated example through the same public API used for
host reads:

```rust
use zeroshot_world_contract::{ViewCache, example};

let (checkpoint, changes, fresh) = example::sequence();
let mut cache = ViewCache::new(checkpoint.position.view.clone());
cache.checkpoint(checkpoint)?;
for change in changes {
    cache.apply(change)?;
}
assert_eq!(cache.get(), Some(&fresh));
```

The web host entry point exports `WorldViewCache` and the generated `WorldRead` types. Construct
the cache with the authenticated view, call `replace(checkpoint.data)` then `apply(change.data)`
for the two example changes, and read `cache.checkpoint`. Call `changeView` immediately when the
host changes identity. The repository/run `WorldPatch` convenience adapter and iframe bridge
keep their existing API; view reads carry no credentials or HTTP routes into that bridge.
