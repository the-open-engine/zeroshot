# Trusted issue delivery

Status: native implementation and local live evidence prepared for independent review.

## Accepted architecture

`builtin.issue-delivery.write@1` is a trusted verifier with an `issue_delivery` runtime binding.
It accepts one `issues` list from ordinary graph bindings and returns one issue URL per entry.
The forge-neutral entry contract keeps URL classification in one source-instance-bound adapter.
Existing source connection metadata and network/CA/redaction helpers supply API authority.

The whole list is checked before mutation. Entries run in order; entry-local refusals accumulate,
while authentication, rate limits, server and transport failures stop the list. Issue nodes share
one serialized lane in each run. GitHub content requests are paced. GitLab descriptions and
comments reuse the existing literal-body escaping. Forgejo resolves names to IDs from a complete,
per-repository cached label catalogue; it never creates label definitions.

Only confirmed creations and comments are recorded. Keys include the qualified logical node and
content, beneath the original run lineage outside workspace rollback. There is no attempted state,
marker or reconciliation search. An interrupted unrecorded write is deliberately sent again.
Labels and closing remain repeatable. Local/direct targets use private atomic files; hosted storage
opts in through defaulted `HostedWorkspaceStorage` methods. Unsupported hosts reject before allocation
and advertise no `openengine.issue-delivery/v1` capability.

Issue nodes are ordinary executable verifiers for graph control, including maps and loops, but are
excluded from delivery-policy counts and workspace writers. Comment delivery permits subsequent
issue nodes. Existing template definitions are unchanged. Protocol and CLI artifacts are generated
by their owning Rust tools; canonical bundled skills generate the plugin copies.

## Live acceptance evidence

All GitHub writes used local runs of the built candidate and explicitly listed
`https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd` in `destinations`.
The isolated fixture copy was pinned to `998c66fa78a9ee21a1b79466f7dc7d1c53cf47cf`.
The fixture and its sibling revision file were left unchanged. No model/provider invocation was
needed: deterministic script nodes supplied the surrounding graph work.

| Case                                                                                               | Run / result                                                                                                                                                           | Issue URLs                                                                                                                                                                                                                                                                |
| -------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Create body, existing label, ordered comments including identical texts                            | `01a24267-1f23-7770-a5ab-298fd7ed8184`; API confirmed body, labels and exact comment order                                                                             | [273](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/273)                                                                                                                                                                                   |
| Existing issue: add/remove labels, remove absent label, comment, close; close again                | `existing` and `closed` runs; final API read confirmed closed and only the added label                                                                                 | [273](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/273)                                                                                                                                                                                   |
| Unknown GitHub label                                                                               | `unknown` run succeeded; GitHub created the unknown label and attached it under this token's permissions                                                               | [274](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/274)                                                                                                                                                                                   |
| Mixed missing issue, new issue and existing issue                                                  | `mixed` run failed with entry 1 / HTTP 404; both following entries were written                                                                                        | [275](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/275), [273](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/273)                                                                                          |
| Over `maxIssues`, outside destinations, pull-request URL                                           | `overlimit`, `outside`, `pullurl` runs each refused; a valid first entry titled `forbidden` was never filed                                                            | No writes                                                                                                                                                                                                                                                                 |
| Script before publication, output consumed by later script                                         | `chain` run succeeded; following script checked and saved the returned URL                                                                                             | [276](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/276)                                                                                                                                                                                   |
| Same list in two real loop rounds                                                                  | `loop` run succeeded; counter reached two, API found one issue and one comment                                                                                         | [277](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/277)                                                                                                                                                                                   |
| Parallel map instances sharing the same two-entry list                                             | `01a24268-5cab-7191-ac54-d19f8de2313e`; both instances settled, API found one issue and comment per content                                                            | [278](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/278), [279](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/279)                                                                                          |
| Controller interrupted after the first issue and comment were durably recorded; `resume --restart` | `01a24269-69f6-7501-8b9f-08900572ae79` → `01a24269-735c-7432-abc0-de82ca3acf0e`; API found exactly one issue and comment for each entry, including the recorded prefix | [280](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/280), [281](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/281), [282](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/282) |

The comprehensive live pass repeated the cases with executable SHA-256
`d09ccfbf59895f272c648d0dd629c6ad4bdd47a6692cd6384507394715fd974a`:

| Final-build case                                                                                                                                 | Run / result                                                                                                                                                               | Issue URLs                                                                                                                                                                                                                                                                |
| ------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Create, ordered identical comments, existing-label changes, absent-label removal, close twice; mixed 404 and valid entries with an unknown label | `01a24286-317f-7f73-aabb-c06e0d9d1f94` and subsequent update/mixed runs; exact API state and comment order checked; unknown label again created by GitHub                  | [283](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/283), [284](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/284)                                                                                          |
| Over limit, outside destinations and pull-request URL                                                                                            | `f-overlimit`, `f-outside`, `f-pullurl` each refused before writes                                                                                                         | No writes                                                                                                                                                                                                                                                                 |
| Script before and output consumer after publication                                                                                              | `01a24286-94df-7c20-bfcc-26bff7889925` succeeded                                                                                                                           | [285](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/285)                                                                                                                                                                                   |
| Two loop rounds and two parallel map instances                                                                                                   | `01a24286-a2a5-7860-851f-4269187b03d8` and `01a24286-b180-7983-835e-c673fd7635e1`; counter reached two; one issue/comment per content                                      | [286](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/286), [287](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/287), [288](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/288) |
| Interrupted after two durable records, then resumed                                                                                              | `01a24286-cd3b-7ea3-ad6e-21091b52dd8c` → `01a24286-db2b-7ac2-9b35-b2021be26b51`; successor observed finished/succeeded before checking exactly one issue/comment per entry | [289](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/289), [290](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/290), [291](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/291) |

The preceding candidate executable, SHA-256
`c7cb2cae2274943392870a1f6766f46d91b89d664351fbb09162eff9a4449b00`, also passed:

| Final publication case                                                                                                         | Run / result                                                                                                                            | Issue URL                                                                               |
| ------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| Create with body, label and comment; consume its URL in a script; a second issue node adds/removes labels, comments and closes | `01a242a7-fd76-7fc1-8511-2819687456a0` finished/succeeded; API confirmed the exact body, ordered comments, final label and closed state | [292](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/292) |

All twenty GitHub issues in those passes were confirmed closed after testing. Including the review
repair check below, the worker total is twenty-one issues and thirty comments, below the per-agent
allowance. All titles and label names use the
required test prefixes. Resume admission returns before execution finishes; evidence collection
waited for the successor's finished status before counting its writes.

A disposable Forgejo 17.0.2 container was exercised through local candidate runs over a trusted local
HTTPS proxy. Two repositories had distinct label IDs. Create-with-labels, ordered comments, add/remove
(including absent labels), closing twice, an unknown-label refusal and continuation to a valid entry
all passed. Its local URLs were `https://127.0.0.1:3102/issue-node-test/first/issues/1` and
`https://127.0.0.1:3102/issue-node-test/second/issues/{1,2}`; all three issues were confirmed closed.
The container is disposable, so these loopback URLs are evidence identifiers rather than durable links.

Live GitLab, GitHub Enterprise and Zeroshot Platform were not available and were not verified.
GitLab/GHE URL and API behavior use offline HTTP fixtures. Platform integration is outside this change.

## Validation and handoff

Review repairs retain legal GitLab namespace/project words instead of treating them as routes;
only the `/-/` separator introduces a project route. This matches
[GitLab's naming rules](https://docs.gitlab.com/user/reserved_names/).
GitLab's resource-level `403 Forbidden` now fails only its entry, including the
[locked-note authorization case](https://gitlab.com/gitlab-org/gitlab/-/raw/v19.5.1-ee/app/policies/issuable_policy.rb).
Authentication failures, insufficient scope, rate-limit responses and incomplete HTTP responses still
stop the list. Classification precedes credential redaction.

Each entry failure is emitted separately through the existing durable diagnostic bridge before
returning a bounded batch summary. A supervisor/public-log replay regression preserves all twenty
large refused-entry reasons and the successful twenty-first entry, with credentials redacted.
Admission and destination regressions cover legal GitLab repository and subgroup names with default
and explicit destinations; forge fixtures use GitLab's actual generic locked-note response.

The repaired CLI, SHA-256
`7bfc465fba0f2216fa5f41ab0f12ea26113c59d36337fba8a94b52e7aa487c07`, passed all twenty
offline CLI cases. The retained reviewed executable failed the corresponding controls: legal paths
were refused, the locked-note response stopped the following creation, and failure details for entries
6–16 disappeared. The repaired executable accepted all eighteen empty-list namespace/default/explicit
destination cases, continued after the locked note, and retained twenty separate redacted failure
records plus the successful twenty-first entry's URL. Both versions used detached submissions and
finished-status polling before complete log replay.

| Repaired-build live case                                                                                                       | Run / result                                                                                                                                                                                                                        | Issue URL                                                                               |
| ------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| Missing issue followed by create with body, label and comment; later add/remove labels, remove absent label, comment and close | `01a242cb-15c9-7ea0-b672-3bd3dc961a90` recorded entry 1's 404 and published the following entry; `01a242cc-3823-7141-9e34-ef9e32fccacc` succeeded; direct API reads confirmed exact body, labels, ordered comments and closed state | [305](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/305) |

That repair verification passed forty focused tests, all twenty-seven added regressions individually
from the shared executable, 146 surrounding admission/comment/failure-log tests, all-target/all-feature
workspace Clippy, strict MkDocs and Opcore against the exact review base. Earlier full-library,
protocol compatibility, CLI, Python, npm/UI and generated-artifact evidence remains retained;
the repair changes no protocol, CLI grammar, template, SDK or plugin artifact.

Focused contract/API, durable-store, serialization, admission and supervision regressions run without
network, including nullable optionals, full-list refusals, pagination, resend after unrecorded writes,
and unsupported hosted targets. Native, coverage, macOS, Windows and Opcore merge-queue lanes remain
required. Local commands, final shared executable paths and hashes are included in the worker handoff.

The preceding response-size repair distinguishes a truncated diagnostic from an incomplete HTTP
response. Issue delivery consumes the rejection body through completion while retaining only the
existing 4 KiB diagnostic prefix; an oversized ordinary entry refusal continues to the next entry.
Actual body-read failures still stop the list, including failures after that prefix filled. The other
forge adapters retain their existing early bounded-capture behavior. Offline regressions cover short
and oversized 400/404/409/410/422/423 refusals on all three forges, premature response closure before
and after the diagnostic bound, and oversized authentication/rate-limit/server errors.

The preceding executable, SHA-256
`4d950960113648725332b3b0a52836d6c4dab0e436daa6680756d55431a6a14f`, passes both
short- and oversized-422 CLI cases; the retained preceding executable attempts only the first
entry in the oversized case. The earlier twenty CLI repair cases also pass on that build.
That focused verification passed forty-two tests, all twenty-nine added regressions individually
from the shared harness, and 413 surrounding admission/comment/GitLab/Forgejo/failure-log tests.

| Final-build live case                                     | Run / result                                                                                                                              | Issue URL                                                                               |
| --------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| Missing issue followed by closing an already closed issue | `01a242eb-955a-7c82-9aab-23dbee3bf229` records entry 1's 404, continues to close issue 305, and leaves it closed; no new issue or comment | [305](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/305) |

The acceptance verifier also completed Docker-target execution against a loopback GitLab fixture:
seven writes, four durable publication records, with workspace snapshots enabled. That evidence and
the preceding independent GitHub/Forgejo checks are retained rather than claimed as freshly rerun
by this repair. Live GitLab/GHE/Platform and the required merge-queue native, coverage, macOS,
Windows, Opcore and image lanes remain pending.

The current repair classifies 403 refusals from the complete response before reducing it to a 4 KiB
diagnostic. Success and refusal responses share the existing 8 MiB API response bound. This preserves
locked/resource classification when the message or an authorization field follows a large field;
invalid JSON/UTF-8, incomplete responses, authentication, rate limits and outages still stop the list.
The superseded prefix-only classification/capture path has been removed.

GitHub source selection now uses the shared exact-origin and installation-prefix matcher before
checking the owner/repository grammar. Pure identity regressions retain hostname, port and prefix
boundary refusals. A portable shipped-CLI regression executes an empty issue graph at both root and
prefixed Enterprise source bases, with its output consumed by the terminal node. macOS selects it
through the existing `startup::` suite; Windows runs the complete portable suite.

The final executable, SHA-256
`dcaabe49c1576d4b3baf7b6a3540283fb2fe54ab1a9728a9e9bdace143161bba`, passes all thirty
offline CLI cases, including short and oversized 403 refusals on each forge and actual requests
through a prefixed Enterprise source. The retained `4d950960…` executable reproduces the failures:
oversized refusals skip the following entry and prefixed Enterprise sources fail before execution.
Verification passed forty-four focused tests, 441 surrounding tests, thirty-one library regressions
individually from the shared harness, and the portable CLI regression from its shared executable.
These checks also retain stops for incomplete bodies, malformed 403 responses, late authorization
fields, rejected tokens, rate limits and server errors.

| Final-build live case                                     | Run / result                                                                                                                              | Issue URL                                                                               |
| --------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| Missing issue followed by closing an already closed issue | `01a24314-efc1-7c50-82ef-81624bc8736e` records entry 1's 404, continues to close issue 305, and leaves it closed; no new issue or comment | [305](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/305) |

The worker total remains twenty-one closed issues and thirty comments. The comprehensive live,
Docker-target, protocol compatibility, SDK and full-suite evidence above remains retained from the
preceding builds; it is not counted as fresh execution of this repair. The unavailable live systems
and required merge-queue gates remain pending as listed above.

## Server-version review repair

Issue-only graphs do not request Git delivery capabilities, so they did not reach the existing
delivery access/version check. Nonempty, fully preflighted issue batches now perform a cancellable
read-only instance-version probe before label reads or writes. Successful checks are cached by the
issue adapter; failed or interrupted checks remain retryable. New controllers, including resumes,
check again. GitHub Cloud skips Enterprise metadata. Empty lists and local refusals remain offline.

The checks reuse the GitHub, GitLab and Forgejo provider version rules without requiring repository
push permissions. Regressions cover each minimum boundary, unknown/missing/malformed versions,
installation prefixes, probe failures, cancellation and connection closure, retry after an upgrade,
cached repeated execution, GitHub Cloud, and preflight/empty-list ordering. Existing issue fixtures
answer the supported-version reads before exercising their mutation scenarios.

The retained published executable reproduced the missing guard in 24 CLI controls: nonempty
issue-only graphs wrote without a version read, including old/unknown-server cases. The repaired
CLI passed the corresponding 24 cases: supported versions precede writes, unsupported/unknown
versions and version-endpoint failures write nothing, and empty/local-invalid batches stay offline.
The earlier thirty CLI refusal/path/diagnostic regressions were rerun with supported-version fixture
responses. The eight added version tests run with the existing macOS issue-module selector and
Windows's full library suite; native execution remains pending those CI lanes.

| Current candidate live check                                                                                                            | Result                                                                                                      | Issue URLs                                                                                                                                 |
| --------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| GitHub Cloud: create with existing label/body, two ordered comments, output consumed, close                                             | Both local runs succeeded; API state and comment order verified; issue closed                               | [339](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/339)                                                    |
| Disposable Forgejo 17.0.2: version read before writes, two repositories, label IDs, comments, update, absent-label removal, close twice | Three local runs succeeded; one version read per controller preceded all other requests; both issues closed | `https://127.0.0.1:3102/issue-node-test/first/issues/6`, `https://127.0.0.1:3102/issue-node-test/second/issues/11` (disposable local URLs) |

These checks used candidate SHA-256
`aec1d2aba496f274a90cf3599ed5a5eba25918385a54e94b28f986395379a09f`. The worker GitHub total is now twenty-two issues and thirty-two comments,
with every issue closed. Live GitLab/GitHub Enterprise/Platform and required merge-queue checks
remain unverified. Earlier comprehensive GitHub/Forgejo/Docker and real OpenAI/Anthropic authoring
checks were independently accepted on the published candidate and remain retained evidence.

## Enterprise Cloud routing repair

The issue adapter had independently constructed GitHub endpoints and routed `*.ghe.com` to the
web host's Server-style `/api/v3` path. It now reuses the shared GitHub Cloud endpoint builder.
Enterprise Server issue delivery retains installation prefixes. Issue outputs and repeat-record
keys remain web URLs. A constructor regression checks the production endpoint without a test
override, including Cloud ports, Server prefixes and look-alike hosts; macOS explicitly selects it,
and Windows's full library suite includes it.

A retained CLI control reproduces both Cloud failures while GitHub.com and prefixed Server
controls succeed. The local TLS proxy exercises actual CLI create, ordered comments, add/remove
labels and close requests, checks their host and path, and checks returned web URLs. It handles
all traffic locally with synthetic credentials; no external request is made.

All four repaired CLI routing cases passed, alongside the retained failing controls. The earlier
54 CLI cases were rerun against this build. The candidate SHA-256 is
`9db5e819ac3d7fa7bc4a4f7deff8cb398518362bcee6d93f401e62fe94a6b2be`.

| Current candidate live check                                            | Result                                                                                                           | Issue URL                                                                               |
| ----------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| GitHub.com: a missing issue followed by closing an already-closed issue | The first entry failed with 404, the second was written; API state confirmed closed; no issue or comment created | [339](https://github.com/the-open-engine/zeroshot-matrix-demo-20260812-3ebd/issues/339) |

The worker total remains twenty-two closed GitHub issues and thirty-two comments. The preceding
comprehensive GitHub, two-repository Forgejo, real OpenAI/Anthropic, Docker and broad-suite evidence
remains retained; it is not counted as fresh execution on this routing repair. Live Enterprise
Cloud/Server, GitLab and Platform, plus required merge-queue gates, remain unverified.

## Coverage-source review repair

The GitHub endpoint-constructor regression and its endpoint fixture helper now live in
`source_code/adapters/issues/tests.rs`. The production module contains only the conditional
module declaration. The repository coverage workflow excludes that test-source path while retaining
the production adapter in its totals. The macOS selector and shared regression inventory use the
new fully qualified test name; Windows continues to run the full library suite.

## Merge-queue CI repair

The portable server-version tests used a Tokio TCP fixture whose listener helper was unnecessarily
gated to Unix. The helper now compiles on Windows too; its implementation is unchanged. The existing
Windows full-suite job and macOS issue-module selector exercise these tests.

The local coverage reproduction also missed the unchanged global line and function floors. Added
regressions cover corrupt and unreadable confirmed-write records, failed atomic commits and recovery,
malformed Forgejo label catalogues stopping before any write, and invalid instance/network settings.
These tests live under the coverage-excluded `tests/` path; production code and coverage policy stay
unchanged. They run in the same Windows and macOS issue-module selections.

The combined local report passes the existing quality script: 95.01% lines, 92.02% regions and
92.02% functions, including every per-file floor. All 33 issue-module tests pass under coverage.
Fresh merge-queue checks, including native Windows execution, remain required.

## Coverage quality follow-up

The next merge-queue run passed native, macOS, Opcore and image checks but failed coverage quality.
Additional issue-node regressions exercise incomplete source identities, invalid invocations and
missing tokens, malformed or truncated successful create replies, and a confirmed create whose
durable log could not be written. They verify refusal before writes or safe retry without a recorded
creation, as appropriate, across the three forges. Production code, coverage exclusions and all
coverage floors remain unchanged. The existing macOS issue-module selector and Windows full suite
include the new tests.

Fresh local collection ran the complete default workspace, UI package and privileged root boundary
selections with CI's test debug level 1, four test threads and one Cargo build job. The report passes
the unchanged quality script: 95.02713% lines, 92.03863% regions and 92.07740% functions, including
every per-file floor. All 37 issue-module tests pass under instrumentation.

The default integration collection had one CLI resume deadline failure. The complete affected
executable passed an isolated retry with one test thread: 82 passed, three ignored, with assertions
and deadlines unchanged. Original results and profiles were retained; strict profile merging passed,
and coverage totals match those measured before the retry. Fresh merge-queue checks remain required.
