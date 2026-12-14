# Git and forge delivery

Keep Git transport independent of forge APIs. Use the [source adapter registry](../source_code/)
for PRs, issues and comments. Preserve the caller's checkout, source revision, branch and remote
identity. [Adapter responsibilities](../../../docs/project/source-code-adapters.md)

Before publication, check the complete candidate against the captured base, including new files and
unresolved index entries. A changed candidate goes back through the graph's reviewers. Preserve
the approved revision and its review metadata through repair and retry. Host-owned validation runs
at the candidate boundary. [Validation contract](../../../docs/concepts/delivery-validation.md)

Reconcile an uncertain write against the exact remote identity before retrying. Keep required
checks, review feedback and queue admission tied to the current head. Confirm the merged result
before reporting success. Follow the [forge delivery rules](../../../docs/guides/forge-delivery.md#scope-and-limits)
for policy refusals, repairable failures and repeated push rejections. [Delivery tests](tests/)

For interrupted head updates, retain only the dispatched mutation after cancellable preflight,
and settle it before cleanup. Only a validated CAS
receipt advances withdrawal authority; preserve earlier-head merge uncertainty until withdrawal
is confirmed. [Head-update cleanup tests](adapter/head/handoff_tests.rs)
