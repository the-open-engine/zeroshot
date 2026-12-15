# Factory Feed v1 interface

Zeroshot World visualizes factories from any backend — hosted Platform factories, local autonomous loops, CI pipelines, or custom adapters — through one self-contained, provider-agnostic **Factory Feed v1** contract (`factory-feed-v1.schema.json`).

World has no dependency on any factory runtime and never reads another tool's internal files from disk.

There are two ways a factory system feeds World:

1. **Embedded host push (`embed.html`)** — Host UIs (such as Zeroshot Platform) embed `embed.html` and send `snapshot-v1` payloads over `postMessage`. See [host integration](host-integration.md).
2. **CLI Factory Feed (`--factory-feed` / `ZEROSHOT_WORLD_FACTORY_FEED`)** — Point `zeroshot world` or `zeroshot-world` at one or more `factory-feed-v1` JSON files or executable commands.

## Usage

```sh
# Visualize hosted or pre-generated factories from a JSON feed file
zeroshot world --factory-feed ./factories.json

# Visualize factories from an executable adapter alongside the current checkout
zeroshot world --factory-feed /path/to/my-factory-adapter

# Combine multiple feeds (for example, Platform + a local adapter)
zeroshot world --factory-feed ./platform.json --factory-feed /path/to/local-adapter

# Set a default feed via environment variable
ZEROSHOT_WORLD_FACTORY_FEED=./factories.json zeroshot world
```

### Source resolution

- Paths ending in `.json` (case-insensitive) are read directly as `factory-feed-v1` JSON files.
- Any other value is resolved as an executable path (or command on `PATH`), invoked directly with no hardcoded subcommands, and its stdout is parsed as `factory-feed-v1` JSON.

## Payload contract (`version: 1`)

The canonical JSON Schema is generated from Rust at [factory-feed-v1.schema.json](factory-feed-v1.schema.json).

```json
{
  "version": 1,
  "at": "2026-12-15T12:00:00Z",
  "runs": [],
  "factories": [
    {
      "name": "payments-api",
      "workSource": "schedule",
      "baseBranch": "main",
      "githubUrl": "https://github.com/acme/payments-api",
      "graphProfiles": [
        {
          "name": "PR Review Factory",
          "graphId": "sha256:...",
          "factoryId": "fac_01...",
          "canStart": true,
          "nodes": [
            { "name": "worker", "kind": "agent", "stage": 0 },
            { "name": "review", "kind": "agent", "stage": 1 }
          ],
          "edges": [
            { "from": "worker", "to": "review" },
            { "from": "review", "to": "worker", "loop": true }
          ]
        }
      ]
    }
  ]
}
```

### Top-level fields

| Field | Required | Description |
|---|---|---|
| `version` | Yes | Must be `1`. |
| `factories` | Yes | Array of `FactoryFeedEntry` records. |
| `at` | No | ISO-8601 timestamp when the feed snapshot was produced. |
| `runs` | No | Optional array of zeroshot run summaries shared across factories. |

### Per-factory fields

| Field | Required | Description |
|---|---|---|
| `name` | Yes | Display name of the factory / settlement. |
| `titlePrefix` | No | Optional zeroshot run-title prefix used to match local runs to this factory. |
| `repoRoot` | No | Optional local Git checkout path (enables local commit/folder history). |
| `githubUrl` | No | Optional remote repository URL for hosted factories with no local checkout. |
| `baseBranch` | No | Base branch name (defaults to `"main"`). |
| `workSource` | No | Work trigger kind (e.g. `"schedule"`, `"issues"`, `"continuous"`, `"webhook"`, `"manual"`). |
| `targets` | No | Target factory names for higher-level / Meta Tower factories. |
| `lanes` | No | Active or idle lane entries (`Lane`). |
| `graph` | No | Optional control-flow graph (`FlowNode`) for lane-based factories. |
| `graphProfiles` | No | Array of `GraphProfile` records (rendered as Foundry compounds next to the town). |
| `roster` | No | Optional crew/agent roster entries. |
| `operations` | No | Optional operations feed (`workflows` / `jobs` / `runs`), rendered as workflow stations. |
| `changes`, `keptChanges` | No | Optional self-improvement proposal records. |
| `history`, `historyTotal`, `deliveredTotal`, `categories` | No | Optional job history and category summaries. |
| `ledgerTimeline`, `changeTimeline`, `runTimeline`, `queueTimeline`, `epicTimeline`, `alertTimeline` | No | Optional replay timelines. |
| `epics`, `ownerAlerts`, `waiting`, `paused`, `lastRunFailed`, `stalled`, `stallConfig`, `triggers` | No | Optional operational status fields. |
| `error` | No | Optional per-factory error message (isolates failures to one entry). |

Unknown fields on both the envelope and factory entries are preserved for additive forward compatibility.

## Rust trait (`zeroshot-world-core`)

Library embedders can implement `zeroshot_world_core::feeds::FactoryFeed` directly:

```rust
pub trait FactoryFeed: Send + Sync {
    fn snapshot(&self) -> Result<FactoryFeedPayload>;
}
```

`FactoryFeedSource::File(PathBuf)` and `FactoryFeedSource::Command(PathBuf)` implement `FactoryFeed` out of the box.
