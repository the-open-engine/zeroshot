---
title: World (beta)
description: 'Replay Git repository history, local coding activity and autonomous factories on an interactive map with zeroshot world.'
---

# World (beta)

World turns Git repositories into an interactive map where each repository is a town and folders
and files grow over time. Run it locally on any checkout with no zeroshot account or API keys,
stream hosted or custom factories onto the same map, or export a timelapse MP4.

Explore a live multi-repository map at
[zeroshot.sh/world](https://zeroshot.sh/world/?utm_source=github&utm_medium=docs&utm_campaign=zeroshot).

## Replay a repository

Run `zeroshot world` from anywhere inside a Git checkout. The local player opens in your browser
and shows the latest frame. Press **Space** to replay from the beginning, drag the timeline to
scrub, or trim the range and choose **Export** to save a clip. Stop the server with **Ctrl+C**.

```bash
zeroshot world
zeroshot world ../another-repo
zeroshot world --all
```

The first two commands show one repository. Replay uses the last fetched default branch
from `origin` when available, falling back to local `HEAD`. It excludes uncommitted edits.
On Windows, replay uses the folder layout. The optional dependency graph requires macOS or Linux.

To open the player for a local directory literally named `render`, pass a path prefix so it is not
parsed as the `render` subcommand:

```bash
zeroshot world ./render
```

## Scope and privacy

By default, `zeroshot world` reads only the selected repository and local zeroshot runs. Broader
sources are opt-in:

- `--all` discovers local repositories from the current workspace, configured World targets and
  recorded zeroshot runs.
- `--include-agents` reads external coding agents' local session archives on this machine.
- `--agent-feed SOURCE` adds provider-neutral agent activity from a JSON file or executable;
  see [Agent feeds](https://github.com/the-open-engine/zeroshot/blob/main/world/docs/agent-feed.md).
- `--target NAME` and `--factory-feed SOURCE` add live or exported factories without requiring a
  local checkout; see [Factory feeds](factory-feeds.md).

Check the visible repository and session names before sharing a recording.

The player listens on loopback and prints its URL. The default is port `4180`, falling back to a
free port if `4180` is busy. Use `--no-open` to keep the browser closed or `--port 0` to request
a free port. World reads history locally; it cannot start or steer agents.

## Options

| Option                  | Description                                                                                 |
| ----------------------- | ------------------------------------------------------------------------------------------- |
| `[PATH]`                | Git checkout to replay. Defaults to the current repository when no feed or `--all` is given |
| `--all`                 | Discover repositories in the workspace, configured targets and local run history            |
| `--include-agents`      | Also read local session archives from external coding agents                                |
| `--target NAME`         | Visualize hosted Platform factories from a configured target (for example, `platform`)      |
| `--factory-feed SOURCE` | Repeatable `factory-feed-v1` JSON file or executable command                                |
| `--agent-feed SOURCE`   | Repeatable `agent-feed-v1` JSON file or executable command                                  |
| `--no-open`             | Print the player URL without opening a browser                                              |
| `--port PORT`           | Bind this loopback port (`0` picks a free port)                                             |

See the [CLI reference](../zeroshot-cli.md#zeroshot-world) for the full command synopsis.

## Next steps

- [Export a video](render.md) — render a local Git history replay directly to MP4 with `zeroshot world render`
- [Factory feeds](factory-feeds.md) — stream hosted Platform factories or custom backends via Factory Feed v1
- [Embed and public snapshots](embedding.md) — embed the player in an `<iframe>` or export sanitized snapshots
