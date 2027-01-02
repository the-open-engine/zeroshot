# Workspace UI

The browser edits profile drafts and displays run history. React Flow and ELK render the graph.
Rust handles outcome and data transformations, profile validation and history replay. The host saves
profiles. See [UI setup](../docs/getting-started/install.md#open-the-workspace-ui)
and [run observation](../docs/guides/observe-and-control.md#browser) for user instructions.

## Build and open

Run these commands from the repository root. The Cargo `ui` feature embeds `ui/dist`, so rebuild
the frontend before rebuilding Rust.

```sh
npm --prefix ui ci --ignore-scripts
npm --prefix ui run build
cargo run -p zeroshot --features ui -- ui
```

Open `http://127.0.0.1:4173/ui/`. Use `--listen 127.0.0.1:PORT` for another loopback port.
Run the server on a trusted single-user host. Ctrl-C stops the UI while detached runs continue.
For frontend development, leave the Rust server running and run `npm --prefix ui run dev`. Vite
serves `http://127.0.0.1:5173/ui/` and proxies requests to the Rust server. Set `ZEROSHOT_UI_TARGET`
to point it at a different backend.

Local profiles use `ZEROSHOT_CONFIG_DIR` and ledgers use `ZEROSHOT_STATE_DIR`. With `--target NAME`,
profiles stay local while the server reads history and manages credentials for the selected target.
Direct `target serve` mounts `/ui/` on the target listener and uses `--storage` for profiles and
history. The browser origin must match `--public-origin`. [Target image guide](../docker/zeroshot-target/README.md)

## Ownership

| Area                                                          | Start here                                                                                                                 |
| ------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| Editor, canvas and draft state                                | [App](src/App.tsx), [workflow projection](src/workflow-projection.ts), [workspace services](src/workspace-services.ts)     |
| Catalog, native graph edits, validation and conditional saves | [Rust workspace API](../zeroshot/src/workspace.rs), [UI routes](../zeroshot/src/profile_ui.rs)                             |
| Embedded assets, origin checks and server lifetime            | [Native server](../zeroshot/src/profile_ui/server.rs)                                                                      |
| History transport and replay                                  | [Native history projection](../zeroshot/src/native_v2_observability/history/), [history reader](src/run-history-source.ts) |

The editor builds profiles from the bootstrap template's authored graph and runtime. Harnesses,
providers and setup requirements come from the host registry. `setupLanes` lists accepted credential
fields. In the standalone UI, `POST /ui/api/setup` accepts `{runtime}` and returns the prepared
runtime and required credential field names by connection. Rust hosts can call
`workspace::profile_setup_with_harnesses` directly. The editor preserves custom connections,
per-node runtimes and unavailable saved selections.
For hosts without a `harnesses` catalog, use the legacy runtime schema. An explicit empty catalog
offers no adapters.

In Run settings, **Auto** uses the first agent worker or verifier for the Active Memory
postmortem and skips it when the graph has no agents. **From agent** follows a named node
through renames. **Explicit** runs a separate agent, even on a script-only graph. **Off**
disables the postmortem. Model edits preserve advanced runtime settings and the timeout.

`runSizes` (`openengine.run-sizes/v2`) lists the host's size IDs and default. Optional `machines` entries provide display labels,
resources and Boost lane counts. With only machine metadata, the picker offers those sizes. With
neither catalog, the user can enter a size. Choosing _Use environment or target default_ removes the runtime override.
The picker shows the supplied CPU, memory, disk and GPU specs for each machine.
Machine metadata stays out of the saved runtime. [Size catalog](src/run-sizes.ts)

`POST authoring` and `POST data` return drafts. `POST profile-outputs` resolves saved-profile calls
against the same authorized snapshot as validation and returns typed paths keyed by profile node.
Save the reference and `writeBindings`. The expanded graph and `Document.profileOutputs` are
transient. A save checks the workspace identity and content revision. Its acknowledgement applies
only to the captured generation. The local profile list reports incompatible entries under `problems`
while keeping usable profiles editable.

## Platform integration

Build `ui/dist` from the host's pinned Zeroshot revision. Mount `embed.html` on the host origin and
permit its same-origin frame, bundled assets and ELK worker in CSP. `index.html` includes the
standalone toolbar. A Rust host can enable Cargo's `workspace` feature to use the authoring and
validation APIs without embedding the UI assets. [Native API](../zeroshot/src/workspace.rs)

In run history, a private answer links to its supervising run. Hosts may supply a same-origin
`runsPath` such as `/orgs/org-id/runs` in the init message. The viewer appends the encoded
logical run ID. Embedded hosts that omit the path show the run label as plain text.
Unfamiliar answerer kinds also display as plain text.

### Bridge version 1

Send `postMessage` only to the expected window and exact origin. The iframe starts with
`{version: 1, type: "ready", requestId}`. Reply using its `requestId`.

```json
{
  "version": 1,
  "type": "init",
  "requestId": "ready-request-id",
  "workspaceId": "opaque-user-org-scope-workspace-id",
  "authority": { "userId": "user-id", "organizationId": "org-id", "scope": "user" },
  "apiBase": "/workspace-api/",
  "theme": "light",
  "csrf": { "cookieName": "__Host-workspace-csrf", "headerName": "X-Zeroshot-CSRF" }
}
```

The authenticated bootstrap returns `version: 1` and `workspace: {kind: "platform", id: workspaceId}`.
Bind the workspace ID to the user, organization and scope. Switching authority requires a new frame.
Protect the old draft first. CSRF settings contain names only. The iframe reads the cookie on
writes. Keep credentials out of bridge messages.

After `init`, every message carries `version`, `workspaceId`, `documentId`, `generation` and
`requestId`. Wait for `state` with `loading: false` and use its current document ID and generation.
The initial ID can be null. [Wire types and validation](src/workspace-bridge.ts)

| Host command           | Payload and effect                                                                                                                          |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `open_profile`         | `nextDocumentId` plus either `profile: {name, graph, runtime}` with optional `revision`, or `templateId`. `"blank"` opens an empty profile. |
| `open_run`             | `nextDocumentId` and `runId`. The reader fetches history through the API.                                                                   |
| `request_save`         | Optional `name` for profile save-as. The reply captures the draft, authority and expected revision in `save_snapshot`.                      |
| `save_ack`             | Reply to the same request and generation with `saved`, `environment` or `problem: {code, message, details?}`. Later edits stay dirty.       |
| `environment_settings` | A `dirty` boolean includes host-owned settings in the environment navigation guard.                                                         |
| `theme`, `navigate`    | Select `light` or `dark`, or request `profiles`, `runs` or `leave`.                                                                         |

The host performs the conditional save. A snapshot carries `profile: {name, graph, runtime, expectedRevision}`
or `environment: {id?, name, definition, expectedRevision}`. Save-as drops the old profile revision.
Open and navigation commands can retry `unsaved_changes` with `discard: true` after user confirmation.
Pending saves still block a switch. Wait for the matching `state` acknowledgement before navigating
away. The frame can request host-side `save` or `defaults` actions.

### Authenticated service paths and history lifecycle

`apiBase` is a same-origin path ending in `/`. Embedded profile opens and saves use the bridge.
For the [environment manager](src/environment-store.ts), set `view: "environments"` and supply a
collection URL in `environmentApi`. `readOnly: true` disables editing. The host authorizes
writes independently. Environment writes include the bootstrap `X-Zeroshot-Workspace` identity.
Preserve the collection URL's query parameters when addressing a resource or recovering a draft.

| Request                                                                | Response or use                                                                                                       |
| ---------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `GET bootstrap`                                                        | Workspace identity, templates, workers, runtime schema and host catalogs.                                             |
| `POST validate`, `POST authoring`, `POST data`, `POST profile-outputs` | Validate or transform a draft, or resolve typed profile output paths.                                                 |
| `GET runs/{id}`                                                        | Admitted definition and projection, both version 2. The standalone run picker also uses `GET runs`.                   |
| `GET runs/{id}/history?after=CURSOR`                                   | Ordered native history page. Omit `after` for the first page, then follow `nextCursor`, even on empty pages.          |
| `GET runs/{id}/events?after=CURSOR`                                    | Server-sent `history` pages and `history_error` problems. Reconnect with `Last-Event-ID`.                             |
| `GET environmentApi` or `GET environmentApi/{id}`                      | List `{environments: [{id, name, revision}]}` or load `{id, name, definition, revision}`.                             |
| `POST environmentApi`, `DELETE environmentApi/{id}`                    | The host saves the snapshot with `expectedRevision`. Delete takes `{expectedRevision}` and returns `{deleted: true}`. |

Steps and Graph replay the same surviving history under the original `runId`. Positions are opaque:
pass `nextCursor` and definition positions back unchanged. Private record selectors are rejected.
A removed suffix requires a reset; a retained position continues exclusively after that event.
The selected position chooses the admitted definition, runtime, occurrence, diagnostics and files.
Queued leaves have no execution ID until a worker starts. Answered question cards show the exact
accepted value and authoritative answer-time label; unavailable historical values remain explicit.
Network readers accept the v5 projection only. File-backed legacy examples use a read-only decoder.

Observation tracks retained history independently of run termination. A finished run can still be
`active` or `collecting`. Drain the observed head before closing the stream. Keep `incomplete`,
`expired` and `unavailable` visible. HTTP denials or invalid history stop reconnects. Browser frames
have an 8 MiB limit. When reading a target, the native server requires the v5 timeline capability
and owns target credentials. For recorded `profileName` and `environmentName`,
discover `openengine.run-launch-names/v1` before sending that value in `x-zeroshot-run-launch-names`
on definition reads. [Reader contract](src/run-history-source.ts)

### MCP server selection

The host may add `mcpServers` to bootstrap. Provide one entry per resolved key. An entry such as
`{"key":"issues","source":"org","account":"user","tools":["get_issue","list_issues"]}`
shows the definition owner and the account used to connect. Omit `source` or `account` when the
launch context is unknown. The other values are `personal` and `shared`, respectively.

The agent inspector uses this catalog only for display. Only server keys and chosen tool names
or `"*"` enter the runtime. Omit the catalog for manual entry. An empty catalog means that no
servers are available. Existing selections stay visible and editable when a server or tool
disappears. Choosing a subset requires at least one tool before saving. The native setup service
returns per-node `mcpRequirements` separately from environment requirements when present.

## Handoff and Trigger

Both workers use the request binding on a verifier. The inspector stores the saved profile,
environment, additional allowed pairs, workspace and requested return artifacts in
`node.launch`. Changing worker replaces its contract. Switching away from a launch clears
that declaration. The runtime dialog edits the parent’s Hand-off reconciliation settings
separately from postmortem settings.

A sleeping Handoff reports the first child in `childRunId` and siblings in
`handoffChildren`. The history view shows the waiting node and these public IDs.
Only the controller can submit a child or wake the parent. See the
[handoff guide](../docs/guides/run-handoffs.md) for the graph and result contracts.

## File capabilities

The host maps environment `seeds` into `submission.workspace.seeds` at launch. Embedded hosts
advertise file actions through `init` according to the permissions they implement.

```json
{
  "files": {
    "kind": "openengine.workspace-files/v1",
    "requestAttachments": true,
    "inspect": true,
    "download": true
  }
}
```

`requestAttachments` enables `GET runs/{encodedRunId}/requests/{encodedRequestId}/files` under
`apiBase`. Require request-read authority and return `{artifacts: {NAME: PublishedFile}}`. Final
publications use the selected definition's `metadata.artifacts` under run-read authority.

Inspect and download send `file_action` with `selection: {runId, requestId?, name, file, action}`.
Here `requestId` identifies the attachment's request. The host checks the workspace and document,
reauthorizes the publication and supplies the preview or download. Direct React hosts can supply
`RunHistoryReader.files` with `attachments`, `actions` and `open`. Standalone viewers show metadata
and CLI/SDK retrieval hints. Managed references identify retained bytes under the original run and an immutable publication path. Local references point to live paths. [File contract](src/file-workflows.ts)

## Verification

Request cards in Steps and Graph read the prepared `values` from request history and render typed
selections literally, with the same disclosures and pagination as recorded answers. Request inputs
can add typed selections beside the required `text` field through the normal input editor.

```sh
npm --prefix ui ci --ignore-scripts
npm --prefix ui test
npm --prefix ui run build
cargo test -p zeroshot --features ui profile_ui --lib
```

For native UI or server changes, run the crate with the feature enabled on Linux or macOS.

```sh
cargo clippy -p zeroshot --all-targets --features ui -- -D warnings
cargo test -p zeroshot --features ui
```

Browser scenarios cover [graph edits](qa/real-user-processes.md), [replay](qa/replay-real-runs.md),
[live runs](qa/live-run-review.md) and [the standalone lifecycle](qa/standalone-integration.md).
