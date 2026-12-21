---
description: Supply live coding-agent sessions and historical spans independently of factories.
---

# Agent feeds

World accepts sessions from local transcript exporters or external agent providers through
Agent Feed v1. A feed can supply live `agents`, historical `timeline` records, and custom
`harnesses`. A session needs an `id` and `title`; the remaining snapshot agent fields are optional.

```sh
zeroshot world . --agent-feed ./sessions.json
zeroshot world --agent-feed ./sessions.json --agent-feed /path/to/local-adapter
zeroshot-world --json --agent-feed ./sessions.json
```

Explicit `--agent-feed` flags override `ZEROSHOT_WORLD_AGENT_FEED`, which accepts one source.
As with `--factory-feed`, paths ending in `.json` (case insensitive) are read as files. Other
sources name a local executable, resolved through `PATH` when appropriate. World invokes it
without arguments or a shell and reads its JSON stdout. Adapter failures and invalid records
appear as source errors while valid sessions remain visible.

An external feed opts into that provider only. Add `--include-agents` separately to read local
machine-wide transcript archives using the existing harness descriptors and overrides.
Payload fields cannot select executables or enable transcript discovery. World itself needs
no login, upload, or remote request to read a saved feed. Only run adapters you trust.

Save this minimal feed as `sessions.json` and run the first command above from a checkout.
The Git URL attaches the session when it uniquely identifies a repository on the map; change
it to your repository URL. Without a matching repository the session remains unattached.

```json
{
  "version": 1,
  "agents": [
    {
      "id": "session-1",
      "title": "Implement a feature",
      "webUrl": "https://github.com/acme/demo",
      "state": "working"
    }
  ],
  "timeline": [
    {
      "id": "session-1",
      "title": "Implement a feature",
      "webUrl": "https://github.com/acme/demo",
      "spans": [[1797000000000, 1797000060000]]
    }
  ]
}
```

World counts live and historical evidence with the same source and session ID once in the
timeline. Overlapping spans are merged, and missing replay bounds are derived from those spans.
Different sources can reuse an ID. IDs and custom harness IDs are namespaced by
the source; original session IDs remain available in `sessionId`.

Prefer explicit `repository` or `run` identity links of the form
`{"source":"provider","id":"external-id"}`. An optional `scope` selects the authorized
workspace scope supplied by a factory feed. World follows verified aliases in that scope.
Unresolved or conflicting explicit links remain unattached. Compatibility feeds can use an
existing `attachedTo` repository/factory name or run ID, a `repoId`, or an unambiguous Git
`webUrl` alias. Repository and run links work without a checkout; provider `cwd` and `repoRoot`
values never authorize local filesystem inspection.

Custom harness metadata uses the snapshot descriptor shape:
`{"id":"custom","name":"Custom Agent","label":"CA","style":{"color":"#3978d4","cloak":"#18365e","glow":"#80bbff"}}`.
Put descriptors in `harnesses` and reference their IDs in each session's `harness` field.

Rust embedders implement `agents::AgentFeed::snapshot` and provide an `AgentFeedSet` through
`WorldConfig::agent_feeds`. Override `cache_key` with a stable, distinct provider namespace
when several providers share a display label. Embedders select all feeds explicitly; the core
never reads feed environment variables.

The generated <a href="../agent-feed-v1.schema.json" download>Agent Feed v1 schema</a> describes the contract.
Saved snapshot-v1 and factory-feed-v1 documents remain readable. Public snapshot export rejects
explicit `--agent-feed` sources, ignores environment feeds, and skips local transcript discovery.
Sessions, spans, and other private activity are removed from public snapshots.
