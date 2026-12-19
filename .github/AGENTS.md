# Repository automation

## Issue triage

The support service owns stage transitions. Only Maintain/Admin users and the verified support
service App can add or remove issue labels. Creation or reopening assigns no default stage.
Stages are `new`, `triage`, and `auto-pN`, `plan-pN` or `manual-pN` with priority `N` from 0 to 3.
`running` and `needs-attention` are overlays. A stage decision grants no publication authority.

[Label reconciliation](../scripts/github-issue-triage.js) uses complete issue event history and
fresh role checks. Keep later authorized decisions when events arrive out of order. Treat the
guard's own corrections as bookkeeping. Use trusted default-branch code and change only the
affected labels. [Workflow](workflows/issue-triage.yml) · [Tests](../tests/tooling/github-issue-triage.test.js)

## CI

[Path routing](ci-path-classifier.js) selects all lanes when [base selection](select-ci-lanes.sh)
cannot recover change history. PRs run quick checks, plus fast non-fail-fast `windows-latest` and
`macos-latest` checks (`pr-cross-os`) when native or World Rust files change. A non-draft PR also
waits for Greptile to finish reviewing its current head.
Merge groups and manual dispatch run the selected full lanes. The [required job](workflows/ci.yml)
checks each lane's outcome. Run the [native tests](../CONTRIBUTING.md#validation) locally.
The Hosted Runs matrix runs the shared v5 contract and portable CLI recovery suites on all
three native OSes, plus local Unix integration. Build its Restic sidecar through the repository's
pinned builder before testing; do not let missing checkpoint tools turn conformance into a skip.

World web changes build and test the player and run CLI replay on Linux. World Rust, shared
fixtures, generated types and the CLI replay script also select the World workspace tests and
macOS and Windows smoke checks. Native changes use the combined CLI in Hosted Runs for replay.
Keep the World steps shared between both jobs so mixed changes run them once. Only the fast
Opcore check applies to World-only changes because the root Cargo workspace excludes World.

## Release

Follow [Publishing](../PUBLISHING.md) when releasing or recovering an artifact. Canonical tags
use the [product workflow](workflows/release.yml). SDK-only revisions use the
[Python workflow](workflows/release-python.yml).
