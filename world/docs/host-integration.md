# Embedding World

Host applications embed the built `embed.html` bundle in an `<iframe>` and exchange versioned `postMessage` events with `EmbeddedTransport`.

Snapshots, including loading envelopes, require `schemaVersion: 1`. Unversioned snapshots
and other schema versions are rejected. Repository browser links use `webUrl` for any Git forge.

## Showcase URL parameters (opt-in)

When omitted, `embed.html` keeps the standard full HUD and interactive defaults. Pass query parameters on `embed.html` to enable website showcase behavior:

| Parameter | Values | Effect |
|---|---|---|
| `autoplay` | `1` \| `true` | Starts timeline playback from the beginning of the replay range (`tlFrac = 0`) when the first non-loading snapshot with timeline history arrives. Stays paused on the latest frame when `prefers-reduced-motion: reduce` is active. |
| `loop` | `1` \| `true` | Loops timeline playback automatically when it reaches the end of the range. |
| `chrome` (or `hud`) | `minimal` | Hides the top toolbar (Overview/brand menu, search, display, reference) and minimap while keeping the interactive canvas, labels, tooltips, and a lightweight bottom playback bar (play/pause, scrubber, date). |
| `scrollZoom` | `focus` | Ignores plain wheel events until the user clicks or focuses the map canvas (or holds `Ctrl`/`Meta`), preventing embedded maps from trapping page scroll. `window` blur or `Escape` re-locks wheel zoom. |

Example iframe URL:

```text
embed.html?autoplay=1&loop=1&chrome=minimal&scrollZoom=focus
```

## Host messages

All host-to-iframe messages must come from the verified parent origin (`event.source === window.parent`).

- `zeroshot-world:status` — full `snapshot-v1` checkpoint payload.
- `zeroshot-world:patch` — incremental `WorldDelta` patch payload.
- `zeroshot-world:capabilities` — updates allowed host capabilities (`recording`, `village`, `openRepository`, `openRun`).
- `zeroshot-world:visibility` — `{ paused: boolean }`. When `paused: true`, pauses active replay playback and suspends rendering work (e.g. when the iframe scrolls off-screen via `IntersectionObserver`). When `paused: false`, resumes rendering and restarts replay playback only if it was paused by host visibility.
- `zeroshot-world:display` — `{ skin?: string, lighting?: 'day' | 'night' }`. Switches the active display skin (`world`, `blueprint`, `orbital`) or lighting mode live without reloading the iframe or resetting replay state.

## Public sanitized snapshot export

Generate a privacy-safe, website-ready snapshot from local checkouts with:

```sh
zeroshot-world --json --public PATH... > world.json
```

`--public` requires `--json`. It preserves settlements, folder histories, and cross-repository relation edges while stripping local machine paths (`repoRoot`, `checkoutRoot`, `branch`, `worktree`, `diff`), commit hashes and messages (`folders[*].recentCommits`, `settlement.releaseReplay`, and replacing `settlement.head` with the non-empty placeholder `"public"`), private agent and operational records (`externalAgents`, `expeditions`, `harnesses`, `runDiscovery`, `markerDiagnostics`, `roster`, `lanes`, `graphProfiles`, operational timelines), heavy `connections`, and per-file relation path arrays (`forward.files`, `reverse.files`). Repository `targets` are cleared to `[]` so towns remain full settlements, and `host` is set to `{ "localActions": false, "village": false }`.
