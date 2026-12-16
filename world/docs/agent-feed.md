# Agent Feed v1

World accepts coding agents from any provider through `agent-feed-v1`. Adapters own
agent identity, activity, paths, and session spans. World routes their supplied
metadata without reading the agents' local files.

```sh
zeroshot world --agent-feed ./agents.json
zeroshot-world --agent-feed /path/to/agent-adapter
```

Both commands accept repeated `--agent-feed SOURCE` flags. A source ending in
`.json` is a JSON file; other sources are executable paths or PATH commands. Commands
receive no arguments and write the payload to stdout. Explicit flags override the
single `ZEROSHOT_WORLD_AGENT_FEED` source. Feed adapters run with the launcher's
permissions. `--public` rejects explicit agent feeds and ignores environment feeds.

```json
{
  "version": 1,
  "harnesses": [
    {
      "harness": "custom",
      "label": "Custom agent",
      "harnessStyle": {
        "name": "Custom",
        "color": "#5794cc",
        "cloak": "#254060",
        "glow": "#81b9ec"
      }
    }
  ],
  "agents": [
    {
      "id": "custom:session-1",
      "title": "Review changes",
      "harness": "custom",
      "attachedTo": "app",
      "state": "working"
    }
  ],
  "timeline": []
}
```

`version` must be `1`. `at` is an optional RFC3339 timestamp. `harnesses` is optional;
its identities provide default labels and styles for matching agents and populate
the snapshot's harness list. New identities without a style use the player's
neutral agent palette. Live `agents` and historical `timeline` entries use
snapshot-v1 `ExternalAgent` records. Unknown extension fields survive publication.
See the generated [JSON Schema](agent-feed-v1.schema.json).

Routing prefers a matching `attachedTo`, then `githubUrl` (or `webUrl`), then an
exact `repoRoot` match. Remote agents need no local checkout. Each list deduplicates
by `id`; later feeds replace earlier records, including records from the built-in
local transcript feed. Unmatched supplied agents remain available without promotion
or path inspection. `--include-agents` adds the existing local transcript scanner;
explicit external feeds do not require it.

Library hosts inject `AgentFeedSet::none().with_feed(Arc::new(adapter))` through
`WorldConfig::agent_feeds`. Implement `AgentFeed::snapshot` to return a typed
`AgentFeedPayload`. Invalid feeds are isolated so repository history still loads.
