# Working on Zeroshot

## Critical rules

- Start or force-stop a Zeroshot run only at the user's explicit request.
- Graph agents work non-interactively. Workers may use Git only in an isolated checkout or
  explicit delivery flow. Validator prompts inspect files and observable outputs without Git commands.
- Keep private service and deployment details and internal acceptance records out of public documentation.
- Keep personal analysis tools outside the repository. For delivery to `main`, follow the
  [pull request requirements](CONTRIBUTING.md#pull-requests).

## Where to look

- [CLI, engine and native tests](zeroshot/AGENTS.md) · [Protocol, generated artifacts and conformance](crates/AGENTS.md)
- [Hosted Runs v5 identity, acceptance and history invariants](zeroshot/AGENTS.md#hosted-runs-v5)
- [Workspace UI](ui/AGENTS.md) · [Python SDK (`the-open-engine-zeroshot`)](sdks/python/AGENTS.md) · [Documentation](docs/AGENTS.md)
- [npm installer (`@the-open-engine-company/zeroshot`)](npm/zeroshot/README.md) · [MCP impact of runtime, workflow and shared skill changes](plugins/AGENTS.md)
- [Target image (`ghcr.io/the-open-engine/zeroshot-target`)](docker/zeroshot-target/README.md) · [Helm chart](charts/zeroshot-target/README.md) · [Publishing and recovery](PUBLISHING.md)
- [Issue triage and label permissions](.github/AGENTS.md#issue-triage) · [Validation commands](CONTRIBUTING.md#validation) · [CI routing](.github/AGENTS.md#ci)

## Editing agent guidance

- Document recurring decisions and specific mistakes. Use the nearest `AGENTS.md` covering the
  files. Create one only for rules unique to that directory. Reserve the root for this index and policy.
- Give each rule one home. State when it applies and what to do in a short instruction. Link to
  the owning code, test or README for detail. Omit change histories and generic advice.
- Keep a sibling `CLAUDE.md` containing only `@AGENTS.md` beside every guide.
- Update or remove stale rules with the change that invalidates them. Fix index links when a guide moves.
