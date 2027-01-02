---
description: 'Register a personal runner and submit a Git-free job through Platform using a local Codex or Claude Code login.'
---

# Run Platform jobs on your machine

Submit to `--target platform` and choose a saved environment to run the job on your machine.
The runner connects outbound, so you need no public listener.

[Install zeroshot](../getting-started/install.md) on the runner and the submitting machine, or
use two terminals on one machine. Jobs can access the runner account's files, logins and
network. Use a dedicated account and only accept work you trust.

## Connect a personal runner

On the **runner**, install Codex and run `codex login` as the account that will run jobs.
For Claude Code, use `claude auth login` instead.

On the **submitting machine**, unset `ZEROSHOT_API_KEY`. Skip the login if already signed in.

```sh
zeroshot target login platform
zeroshot runner register laptop
```

Paste the first printed command on the runner and leave it running. It contains a one-use
code that can appear in shell history or process listings. On shared machines, use an
[enrollment file](../reference/target-runtime.md#register-an-outbound-runner).
Keep the separate restart command for the same account and storage.

Back on the submitting machine, replace the example UUID with the runner ID printed above.

```sh
zeroshot runner show 0192af4c-7b8c-744f-92d3-21cfaa1bc673
```

Check for `online`, `runWorkspaces: true` and `codex/openai` or `claude/anthropic` under
`nativeProviders`. If the login is missing, check the agent CLI and account on the runner,
then restart the runner to refresh its capabilities.

## Send a test job

Save this as `environment.json` in an empty folder on the submitting machine.
Set `targetId` to your runner ID.

```json title="environment.json"
{
  "scope": "user",
  "name": "laptop",
  "definition": {},
  "targetId": "0192af4c-7b8c-744f-92d3-21cfaa1bc673"
}
```

```sh
zeroshot environment set environment.json
```

Copy the **environment reference** (`user:UUID`) from the first line. Check that the runner
ID matches and hosted fallback is off.

Save this as `runtime.json`. Pick a model your login can use. For Claude Code, change the
harness to `claude`, provider to `anthropic` and model to a Claude model ID. Leave provider
credentials out so Platform can select the runner's login.

```json title="runtime.json"
{
  "harness": "codex",
  "provider": "openai",
  "model": "gpt-6.3-astra",
  "workspaceCheckpoints": false,
  "activeMemory": { "graph": false, "repository": false },
  "globalAgents": { "postmortem": { "enabled": false } }
}
```

Substitute the environment reference below to start one agent in an empty workspace on the runner.

```sh
printf '%s\n' '{"task":"Write hello to greeting.txt and read it back."}' > input.json
zeroshot run --target platform --environment-ref user:0192af4c-7b8c-744f-92d3-21cfaa1bc671 \
  --workspace --title "Check runner" --template single-worker \
  --input input.json --uniform-runtime-config runtime.json
```

While the agent works, `zeroshot runner list` shows one slot in use. Look for
`succeeded` in the final `terminalResult`. Inspect the run with `zeroshot logs RUN_ID --target platform`.

## Let a job use the Platform CLI

For a trusted runner, enable **Allow authenticated Platform CLI on runners**
on the saved environment. The equivalent JSON is `"targetPool":{"platformCli":true}`.
If the environment already has pool settings, add `platformCli` to that object.
The default is off. Enable it only if you trust all current and future runners
in that pool to exercise the job’s permissions.

Use `zeroshot list --target platform` in a job with read access. The launcher
uses the job’s identity and a temporary configuration. Your personal target
login stays separate. Disabling the upstream proxy removes support for this
login. On Kubernetes, set `runner.upstreamProxy` to `true` to provide the relay.
Each worker uses its own login. The coordinator keeps the registration
credential.

## Other deployments

For [Docker](https://github.com/the-open-engine/zeroshot/blob/main/docker/zeroshot-target/README.md#connect-an-outbound-runner)
or [Helm](https://github.com/the-open-engine/zeroshot/blob/main/charts/zeroshot-target/README.md#outbound-runner),
use the image's contained runner with a Git source. If you add tools to the image,
enroll each instance at startup. Keep credentials out of the image.

Give each instance its own registration and persistent volume. Each handles one attempt
at a time. Group machines in a [runner pool](../reference/environments.md#runner-priority-and-hosted-fallback).
