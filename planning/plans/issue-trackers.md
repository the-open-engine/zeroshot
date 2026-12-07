# Issue trackers independent of source hosts

Status: v4 (2026-12-04), field choice confirmed. Scope narrowed by the maintainer: one zeroshot PR (the issue
reference in delivery, reading Linear and Jira), then one zero-cloud PR. PR links through tracker
APIs and report comments on tickets are deferred. v4 also fixes a compatibility break in v3 (see
"Compatibility"). Basis: zeroshot `origin/main` `2e297ec4e`, zero-cloud `origin/main` `13a0f3a9`
(engine pin `40905ce6`), Jira Cloud and Linear docs of December 2026.

## Goal

A run can take its task from GitHub Issues, Jira Cloud or Linear while its code lives on GitHub,
GitLab or Forgejo, in any combination. Tracker and code host are chosen independently. The only
thing connecting them is one issue reference the run carries: the issue's canonical URL.

```bash
# Local: the current checkout is the source.
zeroshot run --template software-change --pr \
  --task-from https://acme.atlassian.net/browse/PAY-412
# Named target: the repository is named explicitly (Platform: after the zero-cloud PR).
zeroshot run --target platform --repository acme/api --template software-change --pr \
  --task-from https://linear.app/acme/issue/ENG-42
```

The first reads PAY-412 as the task, changes the checkout, and opens a PR titled `PAY-412: …`.
The customer's own GitHub-for-Jira or Linear integration then links the PR to the ticket.

## Today

Every working issue feature assumes the issue lives in the repository that receives the code:

1. `--task-from` accepts only `github.com/{o}/{r}/issues|pull/{n}`, checks out that repository and
   refuses source overrides (`native_v2_cli/parser/convert.rs:601`). The resolver lives in the
   GitHub code adapter (`source_code/adapters/core/github/review_task.rs`). On a named target the
   CLI asks the target to resolve the URL (`openengine.task-resolution/v1`; the Platform's
   `/native-v2/resolve-task`), so the Platform's own GitHub connection reads private issues.
2. `issueNumber` becomes `Closes #N` in the PR body (GitHub, GitLab, Forgejo) and a GitHub comment
   on the issue. The graph accepts any string; only the delivery node rejects a non-number
   (`native_v2_delivery/adapter/input.rs:69`), after all work is done.
3. Comment delivery's destination and authority belong to the code-host registry.
4. `issue_provider` (resolve + close) has existed since v8 and has no implementation or caller.
5. Platform: the `@app run` webhook, Quick Run and `/native-v2/resolve-task` take the run's
   repository from the issue's repository; the stored default software-change profile declares
   only `task` and `issueNumber`.

## What the reviews changed

- **No generic tracker framework.** Three built-in trackers on distinct hosts need an enum and pure
  functions, not a trait, registry, credential type and error type. The unused `issue_provider`
  module (791 lines) is deleted instead of kept beside a second issue abstraction.
- **Linking starts with the trackers' own integrations.** Jira links a PR whose title (or branch)
  holds the key; Linear links a PR whose body says `Fixes ENG-42` and moves the status itself.
  Writing to tracker APIs needs a second credential path through admission, delivery, resume and
  the Platform, so it is deferred (see "Later").
- **Fixed bugs in v1:** cross-forge `Closes o/r#n` would close an unrelated issue on GitLab or
  Forgejo; `--repository` requires `--target`; scoped Jira tokens and service accounts fail against
  the site URL.
- **Fixed in v4:** v3's new `issue` field would have broken every software-change run from a new
  CLI on the current Platform (see "Compatibility"). The URL now travels in `issueNumber`.

## Delivery

1. **zeroshot PR**: everything below under "zeroshot PR". Released as a minor version: no released
   command, graph, protocol or SDK use stops working.
2. **zero-cloud PR**, after that release: pin bump, one discovery line, the profile check, docs.

## Shape

```
--task-from URL ─┬─ GitHub PR or issue ─► today's resolution (local, or the target's) ─► {task, issueNumber}
                 └─ Jira / Linear issue ─► read by the CLI ─────────► {task, issueNumber: <issue URL>}
source         ──► ordinary rules: local checkout, or --repository with --target
delivery node  ──► issueNumber "" | "42" | issue URL ─► pure parse ─► link text
                                                     placed by the existing forge adapters
```

## zeroshot PR

### The issue reference in delivery (no credentials)

**Input.** No new field. `issueNumber` keeps accepting `""` and a positive decimal, with today's
exact output, and also accepts a canonical issue URL. Graphs, built-in templates and stored
profiles stay byte-identical. Docs describe the field as "the issue this change resolves: its
number in the receiving repository, or its URL".

**Parsing** (`zeroshot/src/issue_tracker/`, pure, no network):

```rust
pub enum IssueTracker { GitHub, Jira, Linear }

pub struct IssueRef {
    pub tracker: IssueTracker,
    pub site: String, // https://github.com | https://acme.atlassian.net | https://linear.app/acme
    pub key: String,  // "acme/api#12" | "PAY-412" | "ENG-42"
    pub url: String,  // canonical form, carried in issueNumber
}

pub fn parse_issue_url(url: &str) -> Result<IssueRef, IssueUrlError>;
```

`issue_tracker` stays pure and free of delivery and source-provider types, because the planned
issue node (see "Boundaries") shares the parser and adds forge issue URLs. The link text lives in
the delivery adapter: `link_text(issue: &IssueRef, forge: &SourceForgeIdentity) -> IssueLinkText`.

Accepted forms, canonicalized (query and fragment dropped, key uppercased):

| Tracker    | Accepted                                                                                                                                       | Canonical                                   |
| ---------- | ---------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------- |
| GitHub     | `https://github.com/{o}/{r}/issues/{n}`                                                                                                        | same                                        |
| Jira Cloud | `https://{site}.atlassian.net/browse/KEY-n`, `…/projects/P/issues/KEY-n`, any `…?selectedIssue=KEY-n`, service-desk queue URLs ending in a key | `https://{site}.atlassian.net/browse/KEY-n` |
| Linear     | `https://linear.app/{ws}/issue/ID-n[/slug][?…][#…]`                                                                                            | `https://linear.app/{ws}/issue/ID-n`        |

Jira custom domains are rejected with a hint to paste the `atlassian.net` URL.

**Link text** (one function, one table):

| Issue                                            | Forge receiving the PR             | Title            | Body line in the generated section                                       |
| ------------------------------------------------ | ---------------------------------- | ---------------- | ------------------------------------------------------------------------ |
| A number, or a GitHub URL of the same repository | any / github.com                   | —                | `Closes #n`, byte-identical to today, including the GitHub issue comment |
| GitHub, other repository                         | github.com                         | —                | `Closes o/r#n`                                                           |
| GitHub                                           | GitLab, Forgejo, GitHub Enterprise | —                | `Issue: <url>` (a closing keyword would name a project on that forge)    |
| Jira                                             | any                                | `KEY-n: ` prefix | `Issue: <url>`                                                           |
| Linear                                           | any                                | —                | `Fixes ID-n` and `Issue: <url>`                                          |

Placement:

- The title prefix is applied once, in `delivery_input` (`native_v2_delivery/adapter/input.rs`).
  That value feeds both `prepare_commit_message` and the PR title (`adapter.rs:722-736`), so
  commits carry the key too, and Jira's Development panel keeps showing them if someone edits the
  title. The existing-key check matches whole tokens (`PAY-412` is not inside `PAY-4120`). The key
  goes first, so GitLab and Forgejo title truncation keeps it.
- The body line is a validated value (one line, bounded, no generated-section markers, no leading
  `/`). `SourceReviewRequest` gains `issue_line: Option<IssueLine>` next to the unchanged
  `source_issue`. The existing generated-section writers place it: `review_body.rs` for GitLab and
  Forgejo, GitHub's metadata writer for GitHub.
- No branch-name change: delivery branches derive only from the delivery run ID
  (`native_v2_delivery.rs:546`), and local runs push the user's own branch.

**Admission.** `prepare_submission` checks the delivery node's `issueNumber` when its binding comes
directly from caller input (the same way comment admission finds `url`): empty, a positive decimal,
or an accepted issue URL. A bad value fails before any work instead of at delivery.

**Targets.** A new discovery extension `issue_references` (`openengine.issue-references/v1`) in the
protocol crate, advertised by the engine's own targets. The CLI refuses a run whose `issueNumber`
holds a URL on a target that does not advertise it, like `openengine.decision-models/v1`
(`controller_authority.rs:690`): the message says the target cannot link issue URLs yet and
suggests a local run. Runs with a number or none never need it. Protocol artifacts are regenerated
through the Rust testkit.

**Cleanup.** Delete `zeroshot/src/issue_provider*`, its cases in `tests/provider_contracts*.rs`
and `tests/provider_bounds*`, the compile-fail doctests in `source_code/provider/mod.rs:3-55`, and
the path in `tests/provider_contracts_architecture.rs`. zero-cloud does not use the module.

### Reading Linear and Jira through `--task-from`

**Routing.**

- GitHub PR and issue URLs keep today's resolution byte for byte, locally and on named targets,
  where the target reads them with its own connection. `resolve_review_with` is unchanged.
- One addition for GitHub (decision 4): with a change graph, a GitHub issue may drive a change in
  another repository, meaning the local checkout or `--repository` with `--target`. The issue is
  resolved exactly as today; the source then follows the ordinary rules and `issueNumber` becomes
  the issue URL. The same-repository case, and every review graph, keep today's checks
  (`validate_review_source`, `validate_local_repository`).
- Jira and Linear URLs: the CLI reads the issue itself, also for named targets, and sends plain
  input. On a named target a Jira or Linear issue requires `--repository`.

**Input shape.** `{task, issueNumber: <url>}` when the root input declares `issueNumber` (the
built-in change templates do when they deliver), otherwise `{task}`. Review-shaped graphs (`url`,
`context`) would need comment delivery on tickets, which is deferred; the CLI says so. Anything
else is a usage error that names both shapes.

**Task text.** `# {title}`, the body as Markdown, one line for the parent or epic, one line per
sub-task (key and title), attachments by name, comments by authorized authors (below), then
`Issue: {url}`. Ticket text is fenced as untrusted quoted data, as fetched GitHub text is today.
GitHub issues keep today's task text (title and body).

**Comments.** Whoever starts the run vouches for the ticket's title and description by choosing
it, as today. Later comments come from other people, so a comment enters the task text only if its
author is authorized, by the same philosophy as PR feedback ("Human feedback requires fresh
repository write/admin access", `docs/guides/forge-delivery.md`). Names, display text and comment
text confer no authority.

- Linear: written by an active Linear account (`Comment.user`). Members and guests count, since an
  admin invites both and guests act as members in their teams; installed apps count, like GitHub
  App bots. Comments relayed from outside Linear (`Comment.externalUser`: Slack and email Asks) and
  comments with no recorded author are left out. Linear has no public or anonymous commenting.
- Jira Cloud: the author must hold _Edit issues_ on the issue, the exact analog of GitHub write
  access: `GET /rest/api/3/user/permission/search?issueKey={key}&accountId={id}&permissions=EDIT_ISSUES`,
  once per author per read. Jira lets a caller run this check only with _Administer Projects_ on that
  project (or site admin), so the Jira credential must be a project administrator for comments to
  count. If Jira refuses the check, every comment is left out, the task text says so, and the CLI
  prints a warning naming the missing permission. Comments by `customer`, `app` or `unknown`
  accounts, and email replies Jira marks with `jsdAuthorCanSeeRequest`, are left out without a check.
  On public Cloud sites with open sign-up (Hibernate, Red Hat), outsiders have ordinary
  `atlassian` accounts, so account type alone is never enough.
- GitHub issue comments stay out, as today. Adding them would change the resolver the Platform
  shares (Quick Run, `/native-v2/resolve-task`) and the GitHub permissions it needs.
- Size: no count or per-comment limit. Authorized comments, oldest first, share the existing 2 MiB
  prepared-input bound (about 500,000 tokens, more than most models' context window). Above it the
  oldest comments are left out and the task text says how many, with the ticket URL. Nothing is cut
  silently.
- The task text ends with one line counting comments left out for authority, e.g. "3 comments by
  authors without project access were not included".

**Reading:**

- Linear: GraphQL `issue(id: "ENG-42")` on `https://api.linear.app/graphql` with
  `Authorization: <LINEAR_API_KEY>` (no `Bearer`). Any `errors` entry is a failure, even with HTTP 200. The returned `url` must name the workspace from the pasted URL, because an API key belongs to
  one workspace and would otherwise read that workspace's ENG-42.
- Jira: `GET /rest/api/3/issue/{key}?fields=summary,description,parent,subtasks,attachment` (plus
  paged comments). Credentials `JIRA_EMAIL` and `JIRA_API_TOKEN` with Basic auth. Classic
  tokens call the site URL. When the optional `JIRA_CLOUD_ID` is set, calls go through
  `https://api.atlassian.com/ex/jira/{cloudId}`, which scoped tokens and service accounts require (checked 2026-12-04: a scoped token gets 401 at the
  site URL and 200 through the gateway; a classic token works at both).
  A 401 message names expiry, revocation and the missing `JIRA_CLOUD_ID` as causes. A 404 reads
  "not found or not visible to {email}".
- ADF to Markdown: paragraphs, headings, lists, code (with language), quotes, links, `inlineCard`
  and `blockCard` as their URL, mentions as `@name`, media as `[attachment: filename]`, panels and
  expands inline. Other nodes keep their text with a short `[unsupported: type]` note.
- Moved issues are followed: the API returns the current key, and the canonical URL uses it.
- Bounds as today: 30 s per call, 2 MiB per response, title ≤ 4 KiB, body ≤ 1 MiB. A Jira 429 or
  Linear `RATELIMITED` is reported with its retry time; reading does not wait.

**Credentials.** The CLI reads Jira and Linear issues with the invoking shell's environment, also
for named targets; hosts are unchanged. Missing credentials fail the command before submission.
Submission-key retries reuse the first prepared input through the existing snapshot cache, whose
identity gains the tracker URL and the selected repository.

**Code.** Readers live in `zeroshot/src/issue_tracker/` beside the parser. The bounded HTTP helper
in `source_code/adapters/forge_http.rs` moves to a shared module both use.

**SDK / MCP / docs.** Python SDK: documents URLs in `issueNumber`, no API change. MCP: nothing.
Docs: the issue section of `docs/guides/forge-delivery.md`, a short Jira and Linear guide
(credentials, the project-administrator requirement for comments, how each tracker links the PR),
and the CLI reference regenerated through the Rust example.

## zero-cloud PR (after the zeroshot release)

1. Bump the engine pin in `Cargo.toml`, and with it the target image.
2. Advertise `issue_references` in `billing/public_api/target_discovery.rs` and
   `boot/local_development.rs`. The discovery literal there lists every extension, so the pin bump
   does not compile without this line.
3. `specialize_issue_delivery` (`run_intents/profiles.rs:413`) accepts an issue URL as well as a
   number, through the engine's `parse_issue_url`.
4. Docs: Jira Automation "Send web request" to a Factory with `{task, issueNumber: <issue URL>}`;
   the console's issue field label; tracker hosts for restricted environments.

No default-profile refresh and no stored-profile migration: the graph does not change, so the CI
check that diffs the stored default against `template show software-change --ship`
(`.github/workflows/ci.yml:676`) stays green. Orgs' custom profiles that bind `issueNumber` work
with tracker URLs as soon as the Platform runs the new engine.

## Compatibility

| Who runs what                                                                   | Result                                                                                                                                                                |
| ------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| New CLI, local                                                                  | Everything works.                                                                                                                                                     |
| New CLI → current Platform, no issue or a number                                | Byte-identical to today.                                                                                                                                              |
| New CLI → current Platform, Jira, Linear, or GitHub issue of another repository | Refused before submission: the target lacks `openengine.issue-references/v1`.                                                                                         |
| Old CLI → new engine or updated Platform                                        | Unchanged; old CLIs never send URLs.                                                                                                                                  |
| Python SDK or API → current Platform, URL in `issueNumber`                      | Default profile: refused by the Platform's number check at submission. Custom profile: fails at delivery, as any non-number does today. Only until the zero-cloud PR. |
| Run started before an upgrade, resumed after                                    | Unchanged; the delivery input shape is the same.                                                                                                                      |
| `@app run`, Quick Run, `/native-v2/resolve-task`                                | Unchanged; `resolve_review_with` keeps its output.                                                                                                                    |
| zero-cloud build at the pin bump                                                | Compiles after the one discovery line (constraints below).                                                                                                            |

**Why not a new `issue` field (v3).** Input bindings have no optional form, so every state field a
step reads is materialized: `issueNumber` is a required state field whose absent value becomes `""`
(`native_v2_templates/values.rs:222`, `openengine-cluster-protocol/src/payload_value.rs:105`). A
new `issue` field would reach every delivery step as `issue: ""`. The engine the Platform runs
rejects unknown delivery input fields (`ManifestInput`, `deny_unknown_fields`,
`adapter/input.rs:10`), so every software-change run from a new CLI on the current Platform would
fail at its last step, or, with v3's capability check, be refused outright. Keeping a separate
field would need the CLI to add the `issue` wiring only for runs that carry a tracker issue: every
built-in template gets two shapes, and the Platform needs a second stored default and a migration.
The cost of the chosen form is a field named "number" that can hold a URL.

**Rust API the zeroshot PR keeps stable** (zero-cloud compiles against it):

- `native_v2_review::{resolve_review_with, ReviewResolutionRequest, ReviewMetadata,
PreparedReview, parse_review_url}` unchanged: zero-cloud builds the request with a struct literal
  (`public_api/quick_run.rs:344`) and implements the trait (`run_intents/github/review.rs`).
- Existing `ReviewResolveError` variants keep their names; new variants are fine, since zero-cloud
  matches with `_`.
- No new fields on `NativeV2CliCommand::TemplateShow` (zero-cloud test fixtures build it).

## Boundaries

A separate session designs an issue node (worktree `git-issue-creation-editing-99d42e`): a trusted
worker beside `builtin.comment-delivery.post@1` that files issues, comments, labels and closes, for
GitHub, GitLab and Forgejo first and Jira and Linear later, with existing issues named by URL. This
work stays clear of it:

- Nothing here writes to issues or tickets from a run. The two ticket-writing items under "Later"
  are not built or extended without the maintainer; ticket comments may go through that node.
- No changes to delivery-node admission (`validate_delivery_policy`, `writer_nodes`, the comment
  node's placement check), no new issue write calls in forge adapters, no Forgejo comments, no new
  `NodeRuntimeBinding` variant. The `issueNumber` value check sits in `prepare_submission`, apart
  from those.
- Shared: `parse_issue_url`. Whichever change lands second merges the two parsers.

## Later (deferred 2026-12-04)

- **PR link through tracker APIs.** Jira `POST /issue/{key}/remotelink` with `globalId` = PR URL
  (an upsert), re-posted resolved after merge, needs _Link issues_. Linear
  `attachmentLinkGitHubPR` / `attachmentLinkGitLabMR` with the `linkKind` matching the body word,
  `attachmentLinkURL` for Forgejo. Needs an explicit `jira`/`linear` connection key on the
  `git_delivery` binding, its own credential holder, redaction, refresh, destination entry and
  resume restoration; a link receipt checkpointed with the delivery state; failures warn only.
- **Report comments on tickets.** `enum CommentDestination { Source(..), Issue(..) }` with the
  source wire unchanged; publication record v2 with a plain-text lineage marker; Jira ADF
  canonical form produced in `prepare_comment_body`; multi-field credentials and an issue branch in
  `native_v2_admission/source_access.rs`; Platform receipt rendering. Unlocks review-shaped graphs
  for Jira and Linear.
- **Platform, with the two above:** Jira and Linear connection presets (`static` kind with exact
  origins; `allowedOrigins` has no wildcards).

## Non-goals

Jira Data Center and custom domains, Azure DevOps, GitLab issues, several repositories for one
issue, Zeroshot changing ticket status itself, keys in branch names, host-side tracker reading,
Platform triggers (webhooks, Linear agent app, Jira agent connector), OAuth connection kinds, and
the retired Node forms (`zeroshot run PAY-412`, `--jira`).

Known edge, documented only: a squash merge uses the PR title as the commit message, so a title
like `PAY-412: handle #comment` can trigger a Jira smart commit if the merger's email matches a Jira
user.

## Tests

- Parser table: every accepted form, look-alike hosts (`atlassian.net.evil.com`), lowercase keys,
  custom domains, GitHub PR URLs under `/issues/`.
- Link-text table per tracker and forge, including the cross-forge GitHub case, the same-repository
  GitHub URL, and the whole-token title check; number output byte-identical to today.
- Built-in templates unchanged: `template show` output for every template and delivery mode equals
  `origin/main`'s.
- Admission: a bad `issueNumber` fails before work; capability refusal on a target without
  `issue_references`; numbers pass on such a target.
- `--task-from`: GitHub PR and issue resolution unchanged locally and through a fake target's task
  resolution; GitHub issue with another repository; review graphs with Jira/Linear refused.
- Fixture HTTP servers for Linear and Jira: success, `errors` with HTTP 200, 401, 404, 429, oversize,
  wrong workspace, moved issue, ADF samples.
- Comment authority: Linear member, guest, app, inactive, `externalUser`, missing author; Jira
  `EDIT_ISSUES` granted, empty result, 403 (all comments left out with the note),
  `customer`/`app`/`unknown`, `jsdAuthorCanSeeRequest`. The note counting left-out comments, and the
  oldest-first cut at the input bound.
- Ignored live contracts per tracker, driven by environment variables like
  `harnesses/live_tests.rs`.

## Decisions (maintainer, 2026-12-04)

1. Ticket writes (PR link through the tracker API, report comments) are wanted but deferred; this
   work ships as one zeroshot PR, then one zero-cloud PR.
2. Merging the PR completes the ticket: GitHub `Closes`, Linear `Fixes`, no per-run choice. Jira
   follows the customer's own Automation rules.
3. Ticket comments enter the task text when their author is authorized, by the same philosophy as
   PR feedback; the size limit is as loose as the existing input bound allows.
4. A GitHub issue can drive a change in another repository through the same routing.
5. A Jira comment author is authorized when they hold _Edit issues_ on the issue; the Jira
   credential must be a project administrator for that check, otherwise comments are left out.

6. The issue URL travels in `issueNumber`; there is no new `issue` field (confirmed after the
   compatibility review).

Also proposed in v4 and not vetoed: GitHub issue comments stay out of the task text.

## Implementation notes (2026-12-04)

Where the zeroshot implementation departs from the design above:

- `--task-from` picks the input shape from the graph's declared initial input: `url` + `context` is a review
  (unchanged; Jira and Linear refused), `task` is a change. A change gets `{task, issueNumber: <url>}`, with
  `issueNumber` only when the graph declares it, and follows the ordinary source rules (`--repository` with
  `--target`, or the local checkout). Before this, change graphs could not take `--task-from` at all.
- A GitHub issue driving a change also travels as its URL in `issueNumber`. Delivery to the same repository on
  GitHub.com turns it back into the number, so the PR keeps `Closes #n` and the issue comment. On today's
  Platform such a run is refused by the missing capability; it never worked there before either.
- The delivery request carries `issue_link: Option<String>` (the finished lines) rather than a typed `IssueLine`.
  `SourceDeliveryAuthority::links_github_com_issues` (default false, true for GitHub on github.com) tells the
  adapter whether `Closes o/r#n` resolves.
- Jira: the gateway is used only after `{site}/_edge/tenant_info` confirms that `JIRA_CLOUD_ID` belongs to the
  issue's site, so a scoped token cannot be pointed at another tenant by a mistyped ID.
- The task is bounded at 512 KiB, not 2 MiB: each node's input is capped at 1 MiB and the whole admitted run at
  2 MiB. Comments are read newest first (Linear `orderBy: createdAt`, Jira `orderBy=-created`) in pages of 50
  (Linear) or 25 (Jira, whose ADF pages are large), at most 10 pages, and the newest that fit are kept, rendered
  oldest first. Jira permission checks are capped at 100 distinct authors; an edited comment also needs its
  editor to pass.
- Jira ADF is rendered without Markdown escaping (agents read it as text) in about 270 lines.
- `--task-from` shape: `url` plus `context` is a review, `task` a change; a pull request with a change graph is
  refused. Jira and Linear retry snapshots are bound to the target's identity, as GitHub review snapshots are,
  and to the shell's tracker credentials, which take the GitHub token's place for a direct target.
- Admission does not reject `issueNumber` values after all: a step may replace the caller's value before
  delivery reads it, and delivery checks it as before. The graph walk only decides whether a target needs the
  capability; it follows `issueNumber` into profile bodies (projected to the profile's fields), and an
  unexpanded profile counts the caller's own `issueNumber`. The legacy issue-only delivery input accepts URLs
  too and leads its title with the Jira key.
- Linear reads at most 250 sub-issues and attachments and says so in the task when there are more.
- The capability check runs for runs (graph walk), saved-profile runs and stacks (the caller's `issueNumber`,
  since the target holds those graphs).
