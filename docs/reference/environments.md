---
description: 'Create, inspect, replace and remove saved environments on a named target.'
---

# Saved environments

An environment can bind a run to registered runners and supply preparation scripts,
file selections, repository assignments and network settings. The hosting target
checks access and chooses where to run the work. The commands below default to
`platform`. Use `--target NAME` for another target that offers environment management.
Sign in with `zeroshot target login NAME` and unset `ZEROSHOT_API_KEY` before managing environments.

## Create and use an environment

Use `zeroshot runner list` to find your [registered runner](target-runtime.md#manage-registered-runners).
Save this example as `environment.json`, replacing the example UUID with your own.

```json
{
  "scope": "user",
  "name": "local-build",
  "definition": {},
  "targetId": "0192af4c-7b8c-744f-92d3-21cfaa1bc673"
}
```

```sh
zeroshot environment set environment.json
zeroshot environment list
zeroshot environment list --scope org
```

The result includes an environment reference such as
`user:0192af4c-7b8c-744f-92d3-21cfaa1bc671`. Add
`--target platform --environment-ref user:UUID` to your usual `zeroshot run`
command, substituting that reference. You can also use `--workspace` to run
without Git when your profile and runner support it. The hosting target reads
the saved environment at submission time.

A new document needs `scope` (`user` or `org`), `name` and `definition`. Choose a name
of up to 64 ASCII letters, digits, dots, underscores or hyphens. Start with a
letter or digit. Omit `id` and `revision` to create. Omitting `targetId` selects hosted execution.
Organization environments can use only organization runners. Use
[connection references](../guides/runtime-environments.md) for credentials.
The document, including variables and scripts, is public configuration.

## Replace a saved environment

Export a fresh document before editing it. This example uses `jq` to update the
startup script. Standard input and a file accept the same JSON.

```sh
env_ref=user:0192af4c-7b8c-744f-92d3-21cfaa1bc671
zeroshot environment show "$env_ref" --json > saved.json
jq '.definition.startup = "make prepare"' saved.json | zeroshot environment set - --json
```

**A replacement writes the entire document.** Keep the original scope, ID and
revision. The target rejects an outdated revision. Export again, review concurrent
changes, then reapply your edits. After an interrupted save, use `list` and `show`
to check what the target saved before trying again.

- Keep `definition` complete. Removing a script or size clears that setting.
- Keep `repositories` and `seeds` or use `[]` to clear them. A new repository
  assignment can require a connection on the hosting target.
- Keep `githubAccess` and `egress` explicit. For `org`, also include `privateAccess`.
  Use `[]` to remove private routes.
- Keep both `targetId` and `targetPool`. Use `"targetPool": null` for one runner,
  or set both fields to `null` to switch entirely to hosted execution.

## Runner priority and hosted fallback

To add another runner and opt into hosted execution before queueing, use a
`targetPool` like this alongside the primary `targetId`.

```json
{
  "fallbackTargetIds": ["0192af4c-7b8c-744f-92d3-21cfaa1bc674"],
  "hostedFallback": { "size": "medium" }
}
```

The first compatible runner with a free slot wins, starting with `targetId`.
**Hosted fallback authorizes future runs to use hosted capacity and connections
at the hosted rate.** It can run before a busy or offline runner becomes
available. Omit `hostedFallback` to wait for a runner under the target's queue
policy. Once accepted, a run stays on its selected target.

Set `targetPool.requirements` to narrow the pool. For example, the following
configuration selects Linux runners with at least 4096 MiB of memory and a
matching site label. It copies files from the selected runner for a Git-free
workspace. Put the files at the same path on each eligible runner. Runner
files cannot be combined with hosted fallback.

```json
{
  "fallbackTargetIds": ["0192af4c-7b8c-744f-92d3-21cfaa1bc674"],
  "requirements": {
    "os": "linux",
    "minMemoryMiB": 4096,
    "labels": { "site": "west" }
  },
  "runnerSeeds": ["build/tools"]
}
```

## Remove an environment

Use the current revision from `list` or `show`.

```sh
zeroshot environment remove "$env_ref" --revision 0192af4c-7b8c-744f-92d3-21cfaa1bc672
```
