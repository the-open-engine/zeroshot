# Shared skills and remote plugins

Edit shared skills in `npm/zeroshot/skills/`. Both plugin packages copy the run, plan and
graph-design skills verbatim. Keep all four npm skills self-contained for installation and native
self-update.

[`scripts/plugins.js`](../scripts/plugins.js) generates `plugins/zeroshot-*` and both marketplace
catalogs. When package content changes, increase the shared SemVer in [`metadata.json`](metadata.json).
Runtime releases have their own version. From the repository root, check against the exact PR base.

```bash
npm run plugins:generate
npm run plugins:check -- --base "$PR_BASE_SHA"
npm run plugins:package
```

## MCP and publication

For runtime or workflow changes, check compatibility with the published MCP tools and cached skills.
Deploy required server support before offering a new package. Compatible hosted fixes need no package
release. After an OpenAI tool metadata change, check its live or held status. Package changes need a
new ZIP and directory review. Claude's directory scans its tracked branch or tag. Verify current
submission requirements with [OpenAI](https://developers.openai.com/plugins/deploy/submission) and
[Claude](https://claude.com/docs/connectors/building/after-publishing).

Use the [review cases](../docs/guides/plugins-review.md) and record the tested commit or ZIP checksum
and client receipts. CI generates and checks the packages. Directory publication is separate.
Keep user-facing install and upgrade instructions in the [plugin guide](../docs/guides/plugins.md).
