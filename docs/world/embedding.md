---
description: 'Embed the World player in an iframe with postMessage controls, export privacy-safe public snapshots, or embed WorldStore in Rust.'
---

# Embed and public snapshots

Host applications embed the built `embed.html` bundle in an `<iframe>` and exchange versioned
`postMessage` events with `EmbeddedTransport`.

Snapshots, including loading envelopes, require `schemaVersion: 1`
(<a href="../snapshot-v1.schema.json" download>snapshot-v1.schema.json</a>). Unversioned
snapshots and other schema versions are rejected. Repository browser links use `webUrl` for any
Git forge.

## Showcase URL parameters

When omitted, `embed.html` keeps the standard full HUD and interactive defaults. Pass opt-in query
parameters on `embed.html` for website showcase behavior:

| Parameter         | Values        | Effect                                                                                                                                                                                                                     |
| ----------------- | ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `autoplay`        | `1` \| `true` | Starts timeline playback from the beginning of the replay range (`tlFrac = 0`) when the first non-loading snapshot with timeline history arrives. Stays paused on the latest frame under `prefers-reduced-motion: reduce`. |
| `loop`            | `1` \| `true` | Loops timeline playback automatically when it reaches the end of the range.                                                                                                                                                |
| `chrome` or `hud` | `minimal`     | Hides the top toolbar (Overview/brand menu, search, display, reference) and minimap while keeping the interactive canvas, labels, tooltips and a lightweight bottom playback bar.                                          |
| `scrollZoom`      | `focus`       | Ignores plain wheel events until the user clicks or focuses the map canvas (or holds `Ctrl`/`Meta`), preventing embedded maps from trapping page scroll. `window` blur or `Escape` re-locks wheel zoom.                    |

Example iframe URL:

```text
embed.html?autoplay=1&loop=1&chrome=minimal&scrollZoom=focus
```

## Host messages

All host-to-iframe messages must come from the verified parent origin
(`event.source === window.parent`):

- `zeroshot-world:status` — full `snapshot-v1` checkpoint payload.
- `zeroshot-world:patch` — incremental `WorldDelta` patch payload.
- `zeroshot-world:capabilities` — updates allowed host capabilities (`recording`, `village`,
  `openRepository`, `openRun`).
- `zeroshot-world:visibility` — `{ paused: boolean }`. When `paused: true`, pauses active replay
  playback and suspends rendering work (for example, when the iframe scrolls off-screen via
  `IntersectionObserver`). When `paused: false`, resumes rendering and restarts replay playback
  only if it was paused by host visibility.
- `zeroshot-world:display` — `{ skin?: string, lighting?: 'day' | 'night' }`. Switches the active
  display skin (`world`, `blueprint`, `orbital`) or lighting mode live without reloading the iframe
  or resetting replay state.

## Public sanitized snapshot export

Generate a privacy-safe, website-ready snapshot from local checkouts with the standalone
`zeroshot-world` binary in the repository's `world/` Cargo workspace. Build the web assets first
on a fresh checkout:

```bash
npm --prefix world/web ci --ignore-scripts
npm --prefix world/web run build
cargo run --locked --manifest-path world/Cargo.toml --bin zeroshot-world -- --json --public PATH... > world.json
```

Add `--include-village` to embed compact SHA-free village atlases for interactive building
drill-down (requires `--public`).

`--public` requires `--json` and cannot be combined with `--factory-feed`. It preserves
settlements, folder histories and cross-repository relation edges while stripping:

- Local machine paths (`repoRoot`, `checkoutRoot`, `branch`, `worktree`, `diff`).
- Commit hashes and messages (`folders[*].recentCommits`, `settlement.releaseReplay`, replacing
  `settlement.head` with the placeholder `"public"`).
- Private agent and operational records (`externalAgents`, `expeditions`, `harnesses`,
  `runDiscovery`, `markerDiagnostics`, `roster`, `lanes`, `graphProfiles`, operational timelines).
- Heavy `connections` and per-file relation path arrays (`forward.files`, `reverse.files`).

Repository `targets` are cleared to `[]` so towns remain full settlements, and `host` is set to
`{ "localActions": false, "village": false }` (with `village: true` when `--include-village`
attaches atlases).

## Rust embedding

Pass resolved inputs to `WorldStore::new(WorldConfig)`, or use the same configuration with
`snapshot_typed(&config, runs)` for a one-shot export. The core does not read environment feeds
or a user configuration directory unless configured; external agent scans and broad discovery are
opt-in.

```rust
use std::sync::Arc;
use zeroshot_world_core::world::{WorldConfig, WorldStore};

let config = WorldConfig::new("/app/world-config")
    .paths(Arc::new(|| vec!["/app/checkout".into()]))
    .focus(Some(0));
let store = WorldStore::new(config);
```
