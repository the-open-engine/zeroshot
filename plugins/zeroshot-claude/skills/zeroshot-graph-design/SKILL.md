---
name: zeroshot-graph-design
description: Design or revise a Zeroshot graph through a guided interview grounded in available repository evidence. Review an ASCII diagram and exact node instructions, select runtimes, then confirm the profile name and local or Platform storage scope before saving through CLI or MCP.
---

# Zeroshot graph design

Design a reusable graph. Ask only about choices that change its behavior. Starting a run requires
a separate request.

## Confirm the starting point

For a local checkout, begin by asking:

> I'll assume you want a reusable code-change graph for the repository this skill was called from: `<invoking directory>`. Is that right, or do you have a different purpose or repository in mind?

If the user describes a process other than a code change, design it from
[What a graph is made of](https://zeroshot.sh/docs/current/concepts/graphs/)
instead of the code-change defaults.

Use the actual invoking directory. In a browser chat without a checkout, ask which repository or
purpose the profile should serve and use available host context, attachments, or user-supplied
evidence instead of inventing an invoking path. Wait for the answer before proposing a graph. If
the user already confirmed the purpose or repository, continue without repeating the question;
otherwise keep the task as a per-run input.

Keep target and transport separate. Explicit MCP/plugin access requires the connected Zeroshot
server; when disconnected, help set it up rather than switching to CLI/local execution. Explicit
CLI access, including Platform through `--target platform`, uses native CLI login without needing
MCP. Use logical tool names below and discover their client-qualified names from the connected
server instead of assuming a host-specific prefix.

Do not ask for harnesses, models, or effort yet.

## Inspect and propose

Read repository guidance, scripts, CI and representative code. Identify routine and change-specific
checks by command and path. Use read-only inspection. If evidence is missing, label the draft
provisional and ask for what you need before offering a runnable profile.

- Use the repository's own build, formatting, lint, type, and test commands where applicable. Scope expensive suites according to its established workflow.
- For a UI, consider browser interaction, visual inspection, accessibility, and existing end-to-end tests. Identify the main flows worth checking; do not add a browser node merely because a dependency mentions a UI framework.
- For services, CLIs, libraries, or infrastructure, choose the corresponding integration, smoke, compatibility, or deployment validation supported by the repository.
- Translate common manual verification into concrete agent actions when tools permit. If a required check needs human judgment, offer an ask node. If it needs unavailable services or credentials, surface that dependency and ask how to handle it. Missing evidence cannot count as a pass.

For code-change graphs, ask: "How should runs deliver changes: leave them local, push a branch, open a PR, or merge?" Reuse any earlier choice and include delivery in the proposal.

Issue-writing workflows can use the trusted `builtin.issue-delivery.write@1` verifier with an
`issue_delivery` binding, without giving a forge token to an agent. Bind its `issues` list from
upstream output or run input; it files new issues, posts comments, adds/removes labels and closes
existing issues on the source forge (GitHub, GitLab or Forgejo). It may run inside loops/maps and
after Git/comment delivery, and does not replace Git delivery. Explicitly select allowed repository
`destinations`; `maxIssues` defaults to 10 per execution (1–1,000). Confirm the target advertises
`openengine.issue-delivery/v1`; a hosted target needs durable issue records before offering it.
See [forge delivery](https://zeroshot.sh/docs/current/guides/forge-delivery/#issue-nodes).

## Keep the graph lean

Start with an implement/repair worker and independent review. Send every relevant rejection to the
worker. Re-review repairs until all required reviewers accept the same workspace. Route
environment failures separately from code defects. Add a node only for distinct work or checks.
Parallelize independent reviews and serialize work that competes for mutable resources.

Write concise node prompts with the task, responsibility, applicable checks, and expected result. Reviewers inspect and verify without repairing the change; remind them that other nodes may execute concurrently. Keep Git commands out of reviewer prompts; use files and observable outputs. Pass task and feedback through graph inputs rather than repeating them in long prompts. Resolve material ambiguities during the interview because runtime agents are non-interactive.

Leave optional deadlines, budgets, and retry restrictions unset unless requested. Do not copy small loop caps from examples. When the graph format requires finite bounds, derive permissive valid values from the current structural ceilings and the proposed graph's execution counts. Explain those required bounds briefly; preserve mandatory protocol limits and never claim the runtime is unbounded.

## Show the proposal

Briefly explain the repository evidence behind the verification choices. Then draw the graph in an inline ASCII code block, using only node titles or purposes, forks/joins, and high-level conditions. Omit schemas, field bindings, runtime details, and plumbing from the diagram.

For example, when two independent reviews are useful:

```text
[Implement / repair]
        |
        +----> [Review code] -----+
        |                        |
        +----> [Verify behavior] -+
                                 |
                       all accept? -- yes --> [Done]
                            |
                            no
                            +----> [Implement / repair]
```

Immediately below the diagram, show the complete authored instructions for every agent node, each in a labeled fenced text block. Quote them verbatim, including any shared authored instruction text. Do not summarize, elide, or hide instructions behind references. Explain variable inputs outside the quoted text. Structural nodes need no invented prompts.

Invite feedback on the graph and wording. After revisions, show the updated diagram and all current node instructions together so the user can review a complete version. Keep simplifying as you iterate. Wait for the user's acceptance; silence is not acceptance.

## Choose runtimes after acceptance

Only after the user is happy with both graph and instructions, ask:

> Which harness, model, provider, and effort would you like? You can use one configuration for all agent nodes or specify them per node. Effort can also stay at the harness default.

Reuse supplied choices and exact model IDs. Resolve ordinary model names through configuration or
official provider documentation. If the provider is unclear, ask which one before producing the plan.

Prefer a continuing worker session and fresh independent reviewer sessions when supported, unless the user chooses otherwise. If runtime constraints require changing the graph or instructions, show the revision and get agreement on it before finalizing.

## Prepare the profile

For MCP, read `get_authoring_catalog` for the connected server's graph/runtime schemas and
templates. Use each tool's typed input schema, without a generic `request` or `action` wrapper.
For CLI, use installed help and version-matched documentation. See the
[review-loop guide](https://the-open-engine.github.io/zeroshot/current/guides/review-loop/) and
[runtime-plan reference](https://the-open-engine.github.io/zeroshot/current/reference/runtime-plan/).

Produce `graph.json` and `runtime.json` in the user's chosen location, or a dedicated local artifact directory if none was specified. When no writable checkout exists, return portable JSON text or downloadable artifacts and say where they exist; do not claim repository writes. Preserve the reviewed node instructions verbatim. Bind every executable node and connect reviewer verdicts and diagnostics to the loop's acceptance condition and repair feedback. Give bound exhaustion and execution failures explicit unsuccessful outcomes.

Validate the exact graph and runtime for the intended target without starting a run. Use
`validate_profile` over MCP. Reuse a successful check unless the graph, runtime or target changes.
If admission validation is unavailable, deliver the design and files and say which checks ran.

## Save the profile

Suggest a name and storage scope. CLI supports local and Platform storage. MCP saves to Platform
user or organization scope. Check access and name conflicts at the destination using the current
session. Confirm only unresolved choices, including replacement. After saving, read back the
profile and compare its node instructions and runtime with the agreed version. Keep the draft
if validation or saving fails. Change the default only at the user's request.

### MCP

Check with `list_profiles` and `get_profile`. Pass `scope`, `name`, `graph` and `runtime`
to `save_profile` and read back with `get_profile`. Use `set_default_profile` for a requested
default. Check required credentials with `list_connections`. For missing credentials, link to
[Platform Connections](https://app.zeroshot.sh) or a verified setup URL. Return the selector,
minimal `initialInput` and the repository, branch and exact commit needed by `submit_profile_run`.
Hand off to the `zeroshot` skill when the user requests execution.

### CLI

Check with `zeroshot profile list`. Save with
`zeroshot profile set NAME --graph graph.json --runtime-config runtime.json` and read back with
`zeroshot profile show NAME`. For a requested default, use `zeroshot profile default NAME`.
For Platform, add `--target platform --scope SCOPE` to each command, using the user's target name
if specified. Follow host credential-store guidance if login is needed.

Check the runtime's required connection fields. If any are missing, ask how to supply them.

- Printed CLI setup commands: use `zeroshot connection set KEY --field FIELD` with repeated hidden prompts and the correct target/scope. Include every connection field because `set` replaces the connection.
- Platform UI: link to `https://app.zeroshot.sh/orgs/ORG_ID/connections?scope=SCOPE` using verified values, or link to [Platform](https://app.zeroshot.sh) and direct the user to Connections.
- At run startup: print a command that prompts without echo and supplies the required variables only to that run.

Keep secret values out of chat, tool arguments and printed commands.

Finish with a copyable `zeroshot run` command containing the saved profile selector, title, input file, and target where applicable, plus minimal input JSON matching the graph. Include startup prompts if chosen. Do not start the run unless explicitly requested.
