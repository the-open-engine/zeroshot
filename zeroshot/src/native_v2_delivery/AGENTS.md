# Git and forge delivery

Keep Git transport independent of forge APIs. Use the [source adapter registry](../source_code/)
for PRs, issues and comments. Preserve the caller's checkout, source revision, branch and remote
identity. [Adapter responsibilities](../../../docs/project/source-code-adapters.md)

Before publication, capture the authenticated target's comparison base without integrating it.
Check the complete candidate, including new files and unresolved index entries. Only an observed
conflict or a mandatory forge rule requires a target update. Send the changed candidate through
the graph's reviewers before delivery can complete. Preserve the approved revision and its review
metadata through repair and retry. Host-owned validation runs at the candidate boundary.
[Validation contract](../../../docs/concepts/delivery-validation.md)

Reconcile an uncertain write against the exact remote identity before retrying. Keep required
checks, review feedback and queue admission tied to the current head. Confirm the merged result
before reporting success. Follow the [forge delivery rules](../../../docs/guides/forge-delivery.md#scope-and-limits)
for policy refusals, repairable failures and repeated push rejections. [Delivery tests](tests/)

For interrupted head updates, retain only the dispatched mutation after cancellable preflight,
and settle it before cleanup. Only a validated CAS
receipt advances withdrawal authority; preserve earlier-head merge uncertainty until withdrawal
is confirmed. [Head-update cleanup tests](adapter/head/handoff_tests.rs)

Contained delivery Git treats workspace configuration as untrusted. Reach transport Git only
through `GitTransport::workspace_command`, and route other contained delivery Git, including the
GitHub adapter's, through `confine_repository_configuration`, which reduces repository and
submodule config to entries that name no program and load no file. Confinement is permanent, so
removed filters and URL rewrites stay removed. Keep the command-line pins as defence in depth.
Local runs with a native environment keep the user's configuration. Test fixtures cannot rely on
workspace config; use marker files under `.git`. [Confinement](command.rs)
