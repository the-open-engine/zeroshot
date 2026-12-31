---
description: 'Understand local folders, Git transport and forge delivery as separate concerns, including exact source identity for contained runs.'
---

# Source-code adapters

Local folders, Git transport, and forge delivery are separate concerns. A local graph without
delivery needs no source identity. Contained repository runs require an exact Git source;
explicit [workspace runs](../concepts/execution.md#file-workspaces) use pinned files instead. The existing push,
PR, and merge nodes keep their receipt, repair, cancellation, and recovery behavior across providers.

| Operation                                    | Required implementation  |
| -------------------------------------------- | ------------------------ |
| Checkout and push over HTTPS or SSH          | Shared Git transport     |
| Review creation, checks, feedback, and merge | Registered forge adapter |

GitHub (including Enterprise), GitLab and Azure DevOps Services have maintained delivery adapters. Self-hosted Forgejo
has a contributed adapter. Other Git hosts support checkout and push through the shared transport
and need an adapter for review and merge. [Forge delivery](../guides/forge-delivery.md)

## Ownership and registration

`zeroshot/src/source_code/provider/` contains effect-free contracts and
`SourceCodeProviderRegistry`. Provider, repository, and review identities are bounded opaque values.
Each adapter owns its repository grammar and policy. The shared source identity carries a canonical
HTTPS web base, including an optional installation path prefix, separately from the Git locator.

Maintained implementations live in `zeroshot/src/source_code/adapters/core/`. Contributions live in
`zeroshot/src/source_code/adapters/contributed/` and register through that folder's `register` hook.
The same registry proves required capabilities during preflight and returns delivery authority
during composition. Metadata-only registration must perform no filesystem, process, credential, or
network effects. The provider's pure `repository_from_remote` hook identifies its forge from a
credential-free Git locator text after the run boundary validates the URL. Contracts stay independent
of protocol and process implementations. The same registry rejects ambiguous matches; both local and named CLI
source selection use it. Explicit instance selection uses the same provider's `repository_from_remote_at`
hook; it must prove that the forge repository matches the Git locator. Runtime registration receives
the selected source and scoped shared Git transport.

Implement `SourceCodeProvider` for descriptor and source operations, and `SourceDeliveryAuthority`
for the existing delivery workflow. A forge owns its credential field, repository and review
grammar, checks, policy, and authoritative merge result. Git effects reuse the shared transport.
A custom API token never acquires GitHub Git authentication authority. Provider credentials are
available only through the admitted delivery connection or private source capability.

Adding a forge needs no new delivery node family or closed forge enum. Embedders can register adapters in
`SourceCodeProviderRegistry` and use registry-aware admission. The contribution acceptance test
admits an opaque nested repository and review ID, uses its own token field and credential refresh,
and drives the existing PR and merge nodes through the supervisor and ledger.

### Contributed adapters

`source.forgejo` is a contributed adapter under
`zeroshot/src/source_code/adapters/contributed/forgejo/`. It registers without effects and gets a
delivery authority only when the run selects `source.forgejo` and a Git transport is admitted. Its
capabilities are `Read`, `Push`, `PullRequest`, `Checks`, `Merge`.

## Target observation

`SourceDeliveryAuthority::observe_review_base` validates the configured target and finds its
unique Git comparison base with the candidate. The adapter may fetch objects. It preserves the
branch, index and worktree. Multiple valid merge bases or insufficient shallow history leave
`reviewBaseRevision` unavailable.
`sourceRevision` records the original admitted source independently of the comparison base.

During PR observation and immediately before merging or enqueuing, refresh forge policy for the
published head. An observed conflict or an enforced requirement to update the branch can cause
reconciliation and review. A count of commits missing from the head describes its ancestry.

## Required behavior

An adapter must observe remote identity before effects, preserve the reviewed candidate SHA and
published ancestry, and reconcile confirmed success after a lost response. It must distinguish
transport errors, authentication refusal, provider policy/schema errors, and candidate repair.
Review creation may allocate a new opaque ID. Merge receipts record the observed integrated revision;
requests cannot predict it.

Source credential values stay out of source records, receipts, profiles, and history.
Shared transport owns bounded capture, redaction, private SSH files, cancellation, and
process cleanup. Recovery preserves the original delivery branch and review identity while obtaining
fresh authorized values.

Run the shared provider contract tests and existing delivery tests, plus the contributed adapter's
own tests. Include unknown/unsupported capabilities, opaque identities, credential rotation,
lost responses, remote branch movement, cancellation, and failed cleanup.

The production registration hook is compiled into the maintained local and hosted factories.
An embedder may provide its own registry to admission and use that registry's delivery authority
when composing a candidate or allocator. Built-in placements use the contributed registration hook.

The registry's coordinated delivery workflow obtains a scoped adapter through
SourceCodeProvider.delivery_authority. Its descriptor advertises the operations that adapter
supports. The `inspect_operation`/`operate` contract supports atomic operations; maintained adapters
return an explicit unavailable error through that interface.
Forge credential fields and default connection requirements belong to the registered adapter.
Generated delivery bindings remain empty until placement selects the source or comment destination;
materialization preserves explicit connection keys and fields. Review receipt links come from the
adapter, so consumers never construct a provider's resource paths from opaque IDs.

Conversation comments are a separate operation exposed through the same registry's optional
comment authority. Pure URL identification and capability admission do not require a Git source.
The native publisher owns bounded create/reconciliation and a durable lineage publication store;
the forge supplies actor, comment identity, paginated reads, creation, and exact review-scope checks.
Comment authority does not acquire Git transport access or a model session.
Its frozen destination includes provider and instance identity. Publication records retain that
destination across retries, including GitLab installation prefixes. The adapter validates the exact
resource permalink; the publisher also checks actor, body hash, and lineage marker.
