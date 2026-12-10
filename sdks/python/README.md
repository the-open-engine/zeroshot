# Zeroshot Python SDK

zeroshot is a workflow engine for coding agents. The Python SDK provides a typed async client for
local, direct and hosted runs. Each platform wheel includes the matching native CLI. Install with
Python 3.11 or newer and import the package as `zeroshot`.

```console
python -m pip install the-open-engine-zeroshot
```

```python
import asyncio

from zeroshot import Client, Preset, UniformRuntime


async def main() -> None:
    runtime = UniformRuntime(harness="codex", provider="openai", model="PROVIDER_MODEL_ID")
    async with Client(runtime=runtime, preset=Preset("software-change", delivery="none")) as client:
        result = await client.run("Add JSON output to the parser and test it.", cwd="/path/to/repo")
        result.raise_for_failure()


if __name__ == "__main__":
    asyncio.run(main())
```

Choose a model available to your provider and configure its credentials before running. The example
edits the selected checkout in place. The default `software-change` preset opens a pull request
when you omit `delivery`. [SDK setup](https://zeroshot.sh/docs/current/guides/python-sdk/) ·
[Client, Run and Stack API reference](https://zeroshot.sh/docs/current/reference/python/client/) ·
[Forge delivery requirements](https://zeroshot.sh/docs/current/guides/forge-delivery/)

## Local, direct, and hosted targets

| Target                                  | How to use it                                                                                                                                                                                                                                                                                             |
| --------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `LocalTarget()` (default)               | The client captures its workspace when opened. Set `cwd=` per run. For an isolated Git checkout, pass `worktree=True` to `run()` or `submit()`. The worktree starts at committed HEAD, or at the fetched upstream with `worktree_base="remote"`. Remove it with `git worktree remove PATH` when finished. |
| `DirectTarget("http://127.0.0.1:8080")` | Connect to an unauthenticated direct target. For a repository run, use the current committed Git source or supply `repository=`, `branch=` and `revision=`.                                                                                                                                               |
| `HostedTarget("platform")`              | Reuse a named target and credentials from the CLI. Hosted stacks submit a set of dependent runs together using `client.submit_stack(request)`. See the [Python stack example](https://zeroshot.sh/docs/current/guides/python-sdk/#submit-a-hosted-stack) for merge and stacked pull-request delivery.     |

On Windows, use `LocalTarget(controller="contained")` if the caller's Job forbids breakaway.
Its Job policy governs what happens when the host closes. Use `Run.force_stop()` for explicit cleanup.

## Exact graph and runtime control

Use `client.list_presets()` and `client.get_preset(name)` to read the native catalog. To submit your own
graph, pass `GraphSpec.from_dict(graph)` and `RuntimePlan.from_dict(runtime)` in a `RunRequest`.
The CLI validates both documents. See the [exact request example](https://zeroshot.sh/docs/current/guides/python-sdk/#pass-exact-protocol-documents).

## Durable observation

`await client.run(...)` waits for a terminal result. `await client.submit(...)` returns a durable
`Run` immediately. Keep `Run.id` and the same handle across answers, failure, resume and replay.
`client.get_run(run.id)` selects that original run. Both `run.watch()` and `run.logs()` accept an opaque
`after` cursor. `run.watch(follow=True)` follows suspensions. Cancelling the await detaches the
observer. A `RunWaitTimeout` exception carries the still-active run.

When waiting raises `RunSuspendedError`, read `question = await run.request()` and send
`await run.answer(answer, request_id=question.request.id)` so the answer reaches that request.
Read the same request after acceptance: `detail = await run.request(request_id=question.request.id)`.
`detail.answer` preserves the accepted JSON, `detail.answered_by.display_name` gives its authoritative
answer-time label, and `detail.answered_at` records acceptance. Identical addressed retries return the
original receipt; conflicting answers cannot replace it.

For hosted v2 recovery, generate an `operation_key` before calling `run.resume()` and reuse it
with identical arguments if the response is lost. Recovery keeps current files unless you request
`discard_workspace_changes=True`. See [recovery options](https://zeroshot.sh/docs/current/guides/observe-and-control/#restart-or-resume-a-failed-run).

## Environment values

With `environment=None`, the CLI selects declared runtime and source-connection fields from the
process environment. An explicit mapping replaces ambient credentials. Native saved connections
and local harness logins still apply.

## Packaging and versions

Install the wheel for your platform. An SDK tag such as `zeroshot-python-v8.0.0_1` produces the
PEP 440 version `8.0.0.post1`. Each native release publishes revision `1`. Later SDK revisions may
use the same native release.

## Standing direction

Use `await run.steer(text)` for direction that each provider conversation receives once, or
`await run.steer(text, mode="once")` for delivery once per node instance. Read delivery receipts
with `await run.vectors()`. [Steering examples](https://zeroshot.sh/docs/current/guides/python-sdk/#standing-direction)

## File workflows

`RunRequest(workspace=True)` selects a workspace without a Git source. Set `copy_workspace=True`
for a managed local copy. Use `RunResult.artifacts` for final publications and
`(await run.request()).request.artifacts` for request attachments. A managed reference identifies
the original run and an immutable publication path for `client.download_file(..., run_id=run.id)`. A local reference points to live
bytes on the local machine. [Upload, download and cleanup examples](https://zeroshot.sh/docs/current/guides/file-workflows/#python-path)
