---
name: zeroshot
description: Use Zeroshot to prepare, run, observe, or troubleshoot explicit multi-agent software work locally or on Zeroshot Platform. Apply when the user names Zeroshot, including 'zeroshot this' or 'zeroshot it' (this orchestrator, not one-shot prompting), or asks about its CLI; do not route ordinary local work into Zeroshot without that intent.
---

# Zeroshot

Zeroshot runs authored graphs of agents, scripts, human decisions and timed waits. Report the
graph's declared outcome and check delivery separately before claiming a PR was created or merged.

Use the connected server's tool schemas for MCP calls and installed CLI help for CLI commands.

## Choose access

Keep execution target and transport separate. An explicit MCP or plugin request uses the connected
Zeroshot server; if disconnected, help the user connect it rather than switching to CLI or local
execution. An explicit CLI request, including `--target platform`, keeps native CLI login and needs
no MCP connection. Otherwise use the available access for the user's chosen target. Never turn a
Platform request into local execution because remote access is missing.

For MCP, shape the task and use the Platform through MCP instructions below. Discover qualified
tool names from the server. If plugin and user-scope copies both exist, submit once.

## Shape the task

Before submitting, inspect the request, repository guidance, existing issue, and enough code to know:

- the desired behavior and observable success;
- material constraints and behavior that must remain unchanged;
- whether a separate worker could implement it and a verifier could judge it.

Fill gaps from available evidence. Choose routine technical details without interrogating the user.
If an unresolved product choice would materially change the outcome, propose the narrowest supported
interpretation and ask one focused question. Do not submit while that decision remains unanswered.
Suggest separate tasks only for independently useful outcomes or real prerequisites.

A browser chat has no implied checkout. Use repository context supplied by the host, attachments,
or the user, and ask for missing evidence needed to shape the task. Do not claim to have inspected
unavailable files or invent a source revision. A plan can remain a draft while execution waits for
the required context.

When the work is vague or large enough to need agreed acceptance criteria, suggest planning it first
with the separate `zeroshot-plan` skill and let the user choose; do not start planning unasked. When
a plan file exists (`.zeroshot/plans/<id>.md`), use its Goal, Context, Acceptance criteria,
Constraints, Decided approach and Decisions as the task. Criteria marked `Check (manual):` need a
person or another environment: tell the run to list them rather than verify them. Carry forward any
constraints from `depends_on` plans. Check that prerequisites outside the run or stack have been
built and merged. Dependent plans sharing a repository, base branch and profile can run together
in a [Platform stack](#submit-a-stack).

Never start a Zeroshot run merely because the skill is available. The user must ask to use Zeroshot.
A worker already executing inside a Zeroshot run should perform its assigned work directly, not start
another run. A failed Platform run does not authorize silently implementing the task locally.

Before telling the user Zeroshot cannot do something, check
[What a graph is made of](https://zeroshot.sh/docs/current/concepts/graphs/)
and the graph and runtime plan references. A search with no hits is not evidence that a feature is
missing.

## Platform through MCP

1. Prefer an existing profile. Use `list_profiles` and `get_profile` in the intended user or org
   scope; inspect its input schema, runtime, and delivery behavior. `get_authoring_catalog` supplies
   authoring schemas, templates, and workspace identity. If a graph needs changing, validate the
   concrete graph/runtime with `validate_profile`; use `save_profile` only when saving is requested.
2. Obtain the exact repository, branch, and committed revision, plus input matching the selected
   profile. The remote run receives that revision, not local uncommitted files. Confirm only
   unresolved source or delivery choices; a request to run an agreed profile already authorizes its
   agreed delivery. Never push missing source or change delivery merely to make submission work.
3. Use `list_connections` to check required named connections in the relevant scope. Missing
   provider credentials lead to [Platform Connections](https://app.zeroshot.sh), not secret values in
   chat or tool arguments. `start_github_connection` and `start_github_installation` return browser
   setup URLs when that setup is requested. `check_connection` may refresh stored credentials; it
   is not a read-only inspection. A saved environment can be inspected with `get_environment`; use
   the submission schema's concrete `environment` or separate `environmentRef` when needed.
4. Submit with `submit_profile_run` using `profile: {scope, name}`, title, `initialInput`, source,
   and a stable nonsecret `submissionKey`. Use `submit_run` for a concrete validated graph/runtime
   when no saved profile fits. Its schema nests the authored definition under `submission`; do not
   wrap either tool in a generic `request` or `action`. Run IDs may be omitted. Retain the complete
   submitted payload and key. If the response is lost, replay those identical values to recover the
   original run receipt; do not invent a new key or require a client-generated run ID. If replay
   cannot establish acceptance, report the uncertainty and stop rather than submitting new work.
5. Keep the submitted `runId` across requests, resumes and checkpoint retries. Use `get_run`, `wait_for_run` with
   its status cursor, and `read_run_logs` with its history cursor. Keep each cursor with its
   stream. A wait lasts up to 30 seconds. Report a suspension that still needs
   input and the final outcome or delivery evidence when available.
6. Discover the deployed `resume_run` and `list_run_checkpoints` schemas before recovery. Keep
   the stable `runId`. If the schema supports run-wide recovery with `operationKey`, let the server
   select the default point; supply `from` for an intentional checkpoint or restart. Generate one
   operation key before the first write and retain the identical request for a lost-response retry,
   even when the run advanced. A new key deliberately starts a new operation. Use only v5
   fields and never downgrade after a canonical
   error. Recovery keeps the exact current workspace; select file restoration only with explicit
   user intent and the advertised workspace option. If the schema cannot honor that choice, refuse
   the mutation. Restart selects the original graph entry, including after an answer or rewind;
   checkpoint recovery keeps its exact saved history prefix. Ordinary answers and waits append.
   Address answers by `requestId`. Read the named request to inspect its accepted JSON, acceptance
   time and authoritative answerer label. An identical retry returns the winning receipt; a conflicting
   answer fails without changing the winner.
   Inspect checkpoints before explicit selection; removed points fail without substitution.
   Use `stop_run` or `discard_run_workspace` only when the user intends that action.

The same server exposes typed environment and Memory operations. Before those writes, capture
`workspace_id` from `get_authoring_catalog` and supply current revisions where required; do not
guess them. Native organization and human-only Memory permissions still apply. Use each discovered
tool schema for its fields, and never send inline provider or Git credentials. MCP does not submit
stacks, resolve issue/PR URLs into pinned source, initialize local history, or expose ACP. Offer the
supported CLI path when the user asks for one of those workflows; do not claim remote support.

## Choose the target

- Local execution omits `--target`. `--cwd DIR` selects a folder (default: invoking folder);
  Git worktrees use their root. File arguments stay relative to the invoking folder. Runs without
  Git delivery need no repository. Keep workspace and active Zeroshot state disjoint; use an external
  `ZEROSHOT_STATE_DIR` when necessary.
- Zeroshot Platform is built in. Try the requested read with `--target platform` using the existing
  login or configured `ZEROSHOT_API_KEY`. If human login is required, follow the host's credential-store
  instructions before `zeroshot target login platform`. [Platform setup](https://app.zeroshot.sh/docs)
- Do not add or set up the built-in Platform target. Named targets store endpoints and login identity,
  not repository configuration.

## Reuse profiles and connections

For a guided interview to design or revise a graph, use the `zeroshot-graph-design` skill.

Prefer a saved profile over inventing a graph or runtime. Inspect its input, runtime, and delivery
behavior before constructing a run. Local profiles need no login; a local default profile applies
when a run names no profile, graph, or runtime:

```console
zeroshot profile list
zeroshot profile show NAME
zeroshot profile list --target platform --scope user
zeroshot profile list --target platform --scope org
zeroshot profile show NAME --target platform --scope org
zeroshot connection list --target platform --scope user
zeroshot connection list --target platform --scope org
```

Inspect saved profiles to see their delivery behavior. New `software-change` templates default to
pull-request delivery. Use `--delivery none` for local-only changes, `--push` for branch publication,
or `--ship` when merge delivery is intended. Custom graphs and saved profiles own their delivery.

## Run locally without a profile

When no saved profile fits and the user has not asked for Platform, run the built-in
`software-change` graph locally. Its default publishes a PR. For local-only work, use
`--delivery none` as shown below; that mode needs only the harness's native login.

1. An in-place `--delivery none` run can use existing edits. Preserve unrelated changes. Local
   push, PR and merge delivery require a clean invoking checkout, including with `--worktree`.
   For an in-place PR or merge, use a branch distinct from its target.
2. Write the shaped task to an input file outside the workspace, for example
   `{"task": "Add JSON output to the status command and cover it with focused tests."}`.
   For a [GitHub, GitLab, Forgejo, Jira Cloud or Linear issue](https://zeroshot.sh/docs/current/guides/issue-trackers/),
   pass `--task-from URL` in place of `--input INPUT.json`.
3. Write a uniform runtime file for the harness you are running in, with your own model identifier
   unless the user names another. Local Claude Code and Codex lanes reuse their native login:

   ```json
   { "harness": "claude", "provider": "anthropic", "model": "MODEL_ID", "effort": "high" }
   ```

   ```json
   { "harness": "codex", "provider": "openai", "model": "MODEL_ID", "effort": "high" }
   ```

4. Validate, then submit the same command without `--validate-only`. This example keeps the work
   local; omit `--delivery none` for PR delivery, or use `--ship` when the user asks to merge:

   ```console
   zeroshot run --title "TASK" --template software-change --delivery none \
     --input INPUT.json --uniform-runtime-config RUNTIME.json --validate-only
   ```

5. Follow the run with `zeroshot status RUN_ID` and `zeroshot logs RUN_ID`. The user can watch it
   in `zeroshot ui` at `http://127.0.0.1:4173/ui/`.
6. Report what each reviewer rejected and what each repair changed, not only the final state. If
   the run exposed a gap the built-in reviewers do not cover, name one reviewer worth adding.
7. Offer to save the setup as the default, so later requests need no files:

   ```console
   zeroshot profile set NAME --template software-change --delivery none \
     --uniform-runtime-config RUNTIME.json --default
   ```

## Review an issue or pull request

The review templates take GitHub.com URLs. `pr-review` checks reproduction, the diff and linked
issues, including browser checks for UI changes. `code-review` runs specialist reviewers on the
same PR input. Both publish one report as a comment. `issue-review` posts an issue comment by
default and accepts `--delivery none` for a report without publication. `--task-from` resolves the title and
body and pins the source before execution.

```console
zeroshot run --title "Review PR 123" --template pr-review \
  --task-from https://github.com/OWNER/REPOSITORY/pull/123 \
  --uniform-runtime-config RUNTIME.json --cwd /path/to/pr-checkout \
  --submission-key review-pr-123
```

Local reviews require clean tracked files and, for a PR, a checkout already at its head. Comment
publication uses the declared `github.GH_TOKEN` connection. Use `--target platform` for hosted source
preparation and credential resolution. With a saved review profile, use `--profile` instead of the
template/runtime/delivery flags. Validate first with `--validate-only`; retry uncertain submission
using the same key and configuration. A published review can report defects. Ordinary `--input FILE`
passes the graph's JSON input unchanged and excludes
`--task-from`. Worker nodes have no mandatory `task` field.

## Adapt the graph

Edit the selected graph. To customize the built-in `software-change` graph, start with its export.

1. Select delivery at export. For local-only work, use
   `zeroshot template show software-change --delivery none > graph.json`. For push, PR or merge
   delivery, use `--push`, `--pr` or `--ship` in place of `--delivery none`.
2. Make the change the user asked for: add a reviewer with one job (security, an end-to-end test
   that boots the app, design), or change the loop's `maxIterations`. Different models or harnesses
   per node need a full `--runtime-config` plan instead of the uniform file. The
   [review loop guide](https://zeroshot.sh/docs/current/guides/review-loop/)
   shows the node shapes and a cross-vendor plan.
3. For a check a script can decide, use a script verifier that emits signals. It needs a full
   `--runtime-config` plan that binds the node to `{"kind": "script", "command": [...]}`, even when
   every agent uses the same model, because the uniform file binds verifiers to agents. Script
   bindings run locally only. For a decision a person must make, use an ask node. For a delay, use
   a wait node. The uniform file supplies the request binding for both.
   [What a graph is made of](https://zeroshot.sh/docs/current/concepts/graphs/) shows where each can go.
4. Validate the edited graph. For per-node runtimes or script bindings, substitute
   `--runtime-config PLAN.json` for the uniform config.

   ```console
   zeroshot run --title "TASK" --graph graph.json --input INPUT.json \
     --uniform-runtime-config RUNTIME.json --validate-only
   ```

Return the validated graph. Start a run, save a profile or set a default only when the user requests
that action. If repeated failures expose a gap in review, suggest the check that would catch it.

## Prepare the execution environment

Environments belong to a run, independently of its profile. A `local:NAME` profile can run on a
Docker target with its own environment. For Docker or Platform, pass
`--environment environment.json` with a flat definition such as:

```json
{
  "setup": "apt-get update && apt-get install -y jq",
  "startup": "npm ci",
  "variables": { "CI": "true" }
}
```

Platform resolves an omitted environment from the repository's User default, then Org default, then
Base. `--no-environment` bypasses defaults. Choose saved environments through Platform's UI or API.
The CLI accepts a concrete JSON file.

On Docker or Platform, setup runs as root before checkout and startup runs as the workspace user
after checkout or recovery. Install shared executables in `$ZEROSHOT_TOOLS/bin` and project
dependencies in the workspace. Root setup changes a direct target container shared by its runs.
On local Linux and macOS, both hooks run as the invoking user in the final checkout and can use
declared hook connections. Windows local runs reject hooks and hook connections.

Setup and startup repeat on resume. Start services in startup. Local and Docker attempts run optional
`teardown` with a 60-second deadline. Platform rejects teardown. Checkpoint continuations restore
supported provider conversations. A root restart starts fresh sessions.

Snapshots include ignored directories such as `target/` and `node_modules/`. Without cloning or
reflinks, allow space for another full workspace copy during staging, plus checkpoint storage.
Before large or parallel runs on tight disks, warn users and suggest cleaning build artifacts or
keeping generated directories outside the workspace where practical.

Shell exports do not persist between hooks or agents; use `variables` for nonsecret values and
`connections` for required secret field names. Hook connections and node connections are separate.

Preparation failures stop before agent execution without spending repair attempts. Inspect the
failed phase and logs; fix the environment instead of requesting unrelated code repairs. Resume
reuses the accepted definition, so an edited environment requires a new run. For a pinned Node
installation and service/Docker conventions, see the
[environment guide](https://zeroshot.sh/docs/current/guides/runtime-environments/).

## Expose a profile over ACP

Start `zeroshot acp` only when the user explicitly asks to expose a Zeroshot graph as an ACP agent.
The experimental endpoint is local-only and owns stdio until its client disconnects:

```console
zeroshot acp --profile local:NAME
```

Check the profile first. It must accept exactly one required string named `task`; every success node
must return exactly one required string named `response`. The runtime must use a registered local harness for
every node, and every executable node must have an agent binding with `sessionScope: node_instance`.
Maps, delivery, runtime connections, MCP servers, and session reload are unsupported.

Each ACP prompt is a separate durable local run. The outer ACP session keeps the workspace and
node provider sessions alive across prompts. Inspect the returned run ID with `zeroshot status` or
`zeroshot logs`; `zeroshot ui` includes the run in local history.

## Validate and submit

Put profile input in a JSON file matching the profile's declared schema. Use a stable, non-secret
submission key for safe retries:

```console
zeroshot run --title "TASK" --profile org:NAME --input input.json \
  --target platform --submission-key KEY --validate-only

zeroshot run --title "TASK" --profile org:NAME --input input.json \
  --target platform --submission-key KEY
```

`--validate-only` materializes and validates without starting a run. A named Platform profile must
still be fetched from the target first, so this command requires Platform access. It does not prove
connection availability.

Repository-mode runs on named targets use an exact committed revision. When selecting source from
a checkout, `--cwd` chooses the folder. Zeroshot prefers its attached upstream, then a unique
eligible HTTPS/SSH remote. Detached worktrees require repository and branch overrides.
`--repository` accepts GitHub `owner/name` or a credential-free HTTPS/SSH clone URL.
Override source only when needed:

```console
--target platform --repository OWNER/REPOSITORY --branch BRANCH --revision SHA
```

Git push uses shared transport. PR and merge require a registered forge. Check the host’s adapter
support for [GitHub, GitLab and Forgejo](https://zeroshot.sh/docs/current/guides/forge-delivery/).
`--source-connection KEY` authorizes source-only HTTPS
(`GIT_USERNAME`, `GIT_PASSWORD`) or pinned SSH (`GIT_SSH_PRIVATE_KEY`, `GIT_SSH_KNOWN_HOSTS`)
credentials. Generic forms require the target's `openengine.git-transport/v1` capability.

When selecting source from a checkout, check whether the remote revision includes the requested
work. Get authorization before pushing or omitting any of it. A target that advertises
[file workspaces](https://zeroshot.sh/docs/current/concepts/execution/#file-workspaces) accepts
`--workspace` without Git source or delivery.

## Submit a stack

A stack submits several dependent tasks to Platform at once, for example the stack manifest the
`zeroshot-plan` skill writes as `.zeroshot/plans/<id>.stack.json`. It is atomic and immutable: every
run uses one repository, base branch and profile, and `needs` decides which runs must succeed before
another starts without passing output between them. Submit one only when the user asks.

Keep the delivery mode the user chose. If the manifest still has a placeholder, use the user's
standing preference when available. Otherwise recommend `merge` first and ask the user to choose.
Check the saved profile for the matching Git delivery node before submission.

- `merge`: each run merges into the base branch before the runs that need it start. The profile
  needs exactly one Git merge delivery node, `merge@2` or `merge@3` (`--ship` templates use
  `merge@3`).
- `stacked_pull_requests`: Zeroshot puts the runs in one line, in dependency order with ties broken
  by run name, and each run opens a pull request against the branch of the run before it. Nothing
  merges; the stack is done when every pull request is open. The profile needs exactly one `pr@2`
  delivery node, the `software-change` default.

Agent bindings in the profile must not declare `GH_TOKEN`. Validate, show the user the printed order
for stacked pull requests, then submit with a stable key and follow it:

```console
zeroshot stack validate STACK.json
zeroshot stack submit STACK.json --target platform --submission-key KEY
zeroshot stack status STACK_ID --target platform
```

`zeroshot stack --help` documents the manifest. Stacked pull requests are reviewed and merged from
the bottom up. GitHub moves a child pull request onto the base branch when its merged parent's
branch is deleted; a squash-merged parent, or a parent changed during review, leaves the pull
requests above it to rebase by hand. `zeroshot stack force-stop` stops every unfinished run; use it
only when the user intends to stop the stack.

## Observe and troubleshoot

Keep the run ID and target:

```console
zeroshot status RUN_ID --target platform
zeroshot watch RUN_ID --target platform
zeroshot logs RUN_ID --target platform
```

The same public run ID follows continuations, rewinds and root restarts. Prefer
`zeroshot answer RUN_ID --request-id REQUEST_ID --input ANSWER.json` for addressed answers.
`zeroshot resume RUN_ID` selects the newest surviving failure checkpoint or continues a held state;
use `--from-checkpoint C1` for an earlier surviving point or `--restart` for the original graph entry.
Current files stay in place unless `--discard-workspace-changes` explicitly restores selected files
or the original prepared files at root. Hosted run-wide recovery uses `--operation-key KEY`;
reuse the identical key and arguments after a lost reply. The CLI uses only advertised capabilities.
Use the original run ID throughout; executions remain selectable by their own execution IDs.

A foreground run streams events. Ctrl-C detaches observation without stopping the run. Use
`zeroshot force-stop RUN_ID --target platform` only when the user explicitly intends to stop it.

For command errors, check `zeroshot --version` and the relevant `--help`; do not revive removed
commands such as `target setup`. If login cannot retain credentials, fix the credential store before
requesting another device code; `zeroshot target login --help` lists the supported
`ZEROSHOT_CREDENTIAL_STORE` modes.

For `connection_unavailable`, list connections for the same target and both relevant scopes. A
static `connection set` replaces the whole named connection, so supply every required field through
repeated `--field` prompts or JSON stdin. Never put secret values in arguments, task files, runtime
configuration, issues, or logs.

After an uncertain submission response, reconcile by submission key before retrying. Do not create a
second logical run. Report submitted, running, verified, delivered, failed, and stopped states
accurately; submission alone is not completion.

If a run fails and the user is still stuck, tell them they can ask in Discord at
https://theopenengine.com/discord, where the team also reviews graphs.

## Initialize Active Memory

For initialization or backfill from local run history, use the separate `zeroshot-memory-init`
skill. It orchestrates isolated discovery followed by graph and repository maintenance through the
resumable `zeroshot memory init` command.
