# World replay (beta)

Run `zeroshot world` inside a Git checkout to watch its history on a map. Each town represents
a repository. Zoom in to see directories, files and line counts. Press Space to play and use
Export to save a clip. Run `zeroshot world render` to save a 15-second MP4 directly from Git
history using Chrome or Chromium. See the [World documentation](../docs/world/index.md)
for scope, privacy and [MP4 export](../docs/world/render.md) options.

For an account's public repositories, pass `@org` for GitHub or an account URL such as
`https://github.com/org`, `https://gitlab.com/group`, or `https://codeberg.org/org`.
Organizations, GitLab groups, and user accounts are supported. Discovery ranks public repositories
by stars, excludes forks and archives, and scans at most 1,000 repositories per API source.
Use `--max-repos` to choose how many to render (default 8, maximum 24). Full Git repository URLs,
including SSH URLs and self-hosted servers, can also be cloned directly.

## Build from a checkout

Use Node.js 24 and the Rust toolchain pinned in the repository. Run these commands at the
repository root.

```sh
npm --prefix world/web ci --ignore-scripts
npm --prefix world/web run build
cargo build --locked -p zeroshot --features world
target/debug/zeroshot world
```

The `world` feature embeds the built web assets in the executable. Rebuild after changing
them. To build the profile editor too, build [ui](../ui/README.md) and use
`--features ui,world`.

## Rust embedding

Pass resolved inputs to `WorldStore::new(WorldConfig)`, or use the same configuration with
`snapshot_typed(&config, runs)` for a one-shot export. The core does not select environment
feeds or a user configuration directory. External agent scans and broad discovery are opt-in.
Target settings, markers, and harness overrides (`harnesses/*.toml`) use the supplied directory.

```rust
use std::sync::Arc;
use zeroshot_world_core::world::{WorldConfig, WorldStore};

let config = WorldConfig::new("/app/world-config")
    .paths(Arc::new(|| vec!["/app/checkout".into()]))
    .focus(Some(0));
let store = WorldStore::new(config);
```

`WorldConfig::repositories` accepts a `RepositoryReader`; its default reads Git checkouts.
`WorldConfig::run_feeds` accepts a `RunFeedSet` of read-only `RunFeed` implementations, keyed by
source and stable run ID. The integrated CLI supplies its native local reader. Standalone
embedders can explicitly supply `CliRunFeed` to use an installed CLI. Without a run reader,
the core reads only supplied factory-feed history and never probes local runs for it.
The standalone launcher also requires `--include-agents` to scan coding-agent transcripts.

Replay keeps admitted graph identity, observed execution attempts, parent links and delivery
receipts when supplied. A terminal result and a delivery are separate facts. Missing worker
intervals remain unknown, and catching up to an incomplete history does not make it complete.

## Check the Rust workspace

From the repository root, build the embedded player assets before checking the separate World
Rust workspace:

```sh
npm --prefix world/web ci --ignore-scripts
npm --prefix world/web run build
cargo fmt --manifest-path world/Cargo.toml --all -- --check
cargo clippy --locked --manifest-path world/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --locked --manifest-path world/Cargo.toml --workspace
RUSTDOCFLAGS=-Dwarnings cargo doc --locked --manifest-path world/Cargo.toml --workspace --no-deps
```

## Check the player

```sh
npm --prefix world/web test
node world/web/tests/e2e-zeroshot.mjs target/debug/zeroshot
```

The last command starts the actual CLI on an ephemeral loopback port with a temporary home and
two local Git repositories. It checks scope, history, opt-in access to external sessions and
MP4 export. The full test needs Chrome with H.264 support. Pass `--smoke` for a player-only check.

## Public snapshot export and embeds

To export a privacy-safe snapshot for static hosting or website embeds (stripping local paths,
commit hashes/messages including `recentCommits` and `releaseReplay` with `settlement.head` set to `"public"`,
agent sessions, operational timelines, heavy `connections`, and relation file lists):

```sh
cargo run --manifest-path world/Cargo.toml --bin zeroshot-world -- --json --public PATH... > world.json
```

`--public` requires `--json`. See [Embed and public snapshots](../docs/world/embedding.md) for opt-in
`embed.html` showcase parameters (`autoplay=1`, `loop=1`, `chrome=minimal`, `scrollZoom=focus`)
and the `zeroshot-world:visibility` host message.

## Supplying agent sessions

Use `--agent-feed ./sessions.json` (repeatable) or `ZEROSHOT_WORLD_AGENT_FEED` to add live
sessions and historical spans independently of factories. Explicit flags override the environment.
External feeds do not enable local transcript scanning; add `--include-agents` separately.
See [Agent feeds](../docs/world/agent-feeds.md) for a working example, custom harness metadata,
identity links, executable adapters and the Rust `AgentFeed` interface.

## Visualizing external factories

World visualizes hosted Platform factories, local daemons, or custom factory loops through the
provider-agnostic [Factory Feed v1](../docs/world/factory-feeds.md) interface:

```sh
zeroshot world --factory-feed ./factories.json
zeroshot world --factory-feed /path/to/factory-adapter
```

The Rust crates here form a separate Cargo workspace to keep the renderer and its test suite
independent of normal CLI builds. The parent CLI links the launcher library in `cli/`, which
uses the replay engine in `core/`. Refresh both lockfiles when changing a shared dependency.

Factory Feed v1 can also supply `workspaces`, an array of typed authorized views, instead of
legacy factory rows. Each view lists its authorized sources and separate repositories,
factories, eligibility links, immutable graph versions, runs, executions, sessions, artifacts
and managed work. An entity identity is `{ "source": "provider", "id": "external-id" }`;
IDs retain their original bytes. Only explicit verified aliases join source namespaces within
the same scope. Labels, repository eligibility and repository references never establish
execution parentage. Each run supplies its own checkout, revision and admitted graph version.

The [snapshot schema](docs/snapshot-v1.schema.json), [feed schema](docs/factory-feed-v1.schema.json)
and [generated consumer fixture](web/src/generated/workspace-fixture.ts) describe this additive
contract. A graph version needs a distinct immutable ID; replacing a factory's graph does not
replace versions referenced by historical runs. Live refreshes retain admitted run history,
while missing or conflicting references produce no visible edge. The renderer receives one
v1 compatibility projection with opaque routing keys and separate display labels. Existing v1
snapshots remain readable, and public export removes native workspace state and activity.
When overlapping views contain different additive fields, `extensionObservations` preserves
their original workspace and scope metadata while entity claims still share one scope.
Refreshes retain canonical identities as same-key alias claims, so later competing mappings
stay unresolved. Feed failures preserve admission history while the snapshot reports current errors.
Eligible repositories expose their factories' graph profiles; only each run's explicit repository
link assigns its activity. Sessions can supply `started`, `ended`, `live`, `state`, activity `spans`
(epoch milliseconds) and timestamped `observations` for live display and replay. Refreshes retain
that activity evidence and additive identity metadata without replacing admitted endpoints.
An explicit session end stops replay even when the source supplies no final activity observation.

The [authorized read contract](docs/world-read-v1.md) defines portable versioned checkpoints,
atomic changes and optional scoped detail reads, with generated schemas and synthetic examples.
Hosts opt into its separate discovery extension only when they implement those routes.
