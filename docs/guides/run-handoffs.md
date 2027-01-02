---
description: 'Send part of a graph to a child run in a different environment, wait for results or continue after submission.'
---

# Handoff and Trigger

Use **Handoff** when the next step needs a child run’s result. Use **Trigger** when
successful submission is enough. Both select a saved profile and an environment.
Local runs start local children. On a target that advertises
`openengine.run-launches/v1`, the target controller owns submission and scheduling.
Choose a target environment to place the child on a supported runner.

| Worker                  | When the graph continues         | Output                                  | Signal             |
| ----------------------- | -------------------------------- | --------------------------------------- | ------------------ |
| `builtin.run.handoff@1` | The child succeeds               | Child result and selected files         | `launch.succeeded` |
| `builtin.run.trigger@1` | The controller accepts the child | A record with a required string `runId` | `launch.accepted`  |

## Configure the node

Use a verifier with a `{"kind":"request"}` runtime binding. For example, this node
runs a saved profile that accepts and returns null.

```json
{
  "kind": "verifier",
  "name": "check",
  "worker": "builtin.run.handoff@1",
  "launch": {
    "profile": "smoke-test",
    "environment": "linux",
    "workspace": { "kind": "fresh" }
  },
  "input": { "kind": "null" },
  "output": { "kind": "null" },
  "inputBindings": [],
  "writeBindings": [],
  "attempts": 1,
  "signals": { "launch": ["succeeded"] },
  "diagnostic": {
    "kind": "record",
    "fields": { "message": { "type": { "kind": "string" }, "required": true } }
  }
}
```

Locally, save the child with `zeroshot profile set`. Add
`--bind-environment linux=linux.json` to the parent submission. The file contains
a [runtime environment](runtime-environments.md), for example
`{"variables":{"TEST_SUITE":"smoke"}}`. Bind each alias once, including those used
by nested children. On a supported hosted target, use saved environment names.

To pass data, make the node input a record. Bind the child’s initial value to its
`input` field. Optional sibling fields `profile` and `environment` select from the
default pair and any additional pairs listed in `launch.choices`. For example,
`[{"profile":"smoke-test","environment":"gpu"}]` adds one allowed pair. Preflight
checks every candidate, including its input and output types. A selector cannot
supply a new repository, runtime or credentials.

Use ordinary write bindings to copy output into parent state. To receive a published
file, list its name in `launch.artifacts` and declare a matching `filepath` output
field. Every successful child exit must publish it. Child data fields and artifact
names must be distinct. See [file workflows](file-workflows.md).

## Select the workspace

- `{"kind":"fresh"}` starts from the declared inputs and environment seeds, even
  when the parent is in a Git checkout.
- `{"kind":"repository","repository":"owner/project","branch":"main"}` selects
  another authorized source. Use a full `revision` instead of `branch` to pin a
  commit. Omit both for the default branch head.
- `{"kind":"parent_checkout"}` captures the current Git work on a dedicated branch.
  The child works independently and can publish through its normal delivery flow.
- `{"kind":"parent_checkout","returnChanges":true}` requires Handoff and a child
  with a single push-only Git delivery. The parent verifies the returned revision
  and integrates it before continuing. Choose this only on a target that supports
  Git transfer. Keep parent delivery after all returns.

On Platform, a hosted or registered runner can publish a parent checkout and
receive the result from either kind of runner. Both need authorized access to
the same repository. A returning child uses its own Git credentials to push
to the reserved branch. The parent verifies the pushed commit against the
snapshot before it integrates the changes.

### Hand-off reconciliation

At a parallel or map join, the parent combines the retained changes in graph order.
The order in which children finish does not pick a winner. A clean integration
needs no model call. On conflict the parent uses an isolated repair workspace.

The runtime can inherit an agent from the parent graph, select one with
`globalAgents.handoffReconciliation.sourceNode`, or supply an explicit runtime.
Checkout and return fails preflight when there is no eligible parent agent and
no explicit runtime. This example also customizes the repair instructions.

```json
{
  "globalAgents": {
    "handoffReconciliation": {
      "runtime": {
        "kind": "agent",
        "lane": { "harness": "codex", "provider": "openai" },
        "model": "gpt-5-mini"
      },
      "instructions": "Preserve both sets of tests when combining changes."
    }
  }
}
```

## Waiting, recovery and errors

Each visit submits as soon as its branch reaches the node. Other runnable branches
continue. When only waits remain the parent can release its lane, so a single lane
can run both parent and child. The controller prioritizes returning parents and
their attached work. A returned child can unblock one branch while siblings wait.

When a registered runner accepts offline submissions, a queued child can wait
for that runner without occupying a lane. The selected Git snapshot stays
pinned while it waits. A child that reaches its queue deadline fails the
Handoff. If the parent’s runner is offline when a result arrives, the controller
retains the result until the parent can resume on that runner.

Use the verifier error route for a refused invocation or failed Handoff. Retrying
delivery of a submission receipt reuses the visit. Rewinding before a Handoff
abandons that visit and reaching it again creates a fresh one. A Trigger child
continues independently after acceptance, including when the parent stops.
