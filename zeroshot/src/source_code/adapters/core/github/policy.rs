use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;

use super::*;
use super::super::ci_diagnostics::{MAX_FAILURE_DIAGNOSTIC_CHARS, bounded_text, include_job_logs};

#[path = "policy/checks.rs"]
mod checks;
use checks::{RequiredChecks, classify_required_checks, failure_diagnostic};

pub(super) const POLICY_QUERY: &str = r#"
query($owner: String!, $name: String!, $number: Int!, $endCursor: String, $head: String!, $branch: String!) {
  repository(owner: $owner, name: $name) {
    nameWithOwner
    mergeQueue(branch: $branch) {
      id
      entries(first: 100) {
        totalCount
        queuePageInfo: pageInfo { hasNextPage endCursor }
        nodes { id enqueuedAt jump pullRequest { id baseRefName repository { nameWithOwner } } }
      }
    }
    pullRequest(number: $number) {
      id
      number
      state
      merged
      mergeCommit { oid }
      mergeable
      mergeStateStatus
      reviewDecision
      isDraft
      isInMergeQueue
      isMergeQueueEnabled
      autoMergeRequest { enabledAt }
      baseRefName
      baseRef {
        name
        target { oid }
        compare(headRef: $head) { behindBy baseTarget { oid } headTarget { oid } }
        refUpdateRule {
          requiredApprovingReviewCount
          requiredStatusCheckContexts
          requiresCodeOwnerReviews
          requiresConversationResolution
          requiresLinearHistory
          requiresSignatures
        }
      }
      headRefName
      headRefOid
      commits(last: 1) {
        nodes {
          commit {
            statusCheckRollup {
              contexts(first: 100, after: $endCursor) {
                pageInfo { hasNextPage endCursor }
                nodes {
                  __typename
                  ... on CheckRun {
                    name
                    status
                    conclusion
                    detailsUrl
                    databaseId
                    checkSuite { app { databaseId } }
                    isRequired(pullRequestNumber: $number)
                  }
                  ... on StatusContext {
                    context
                    state
                    description
                    targetUrl
                    isRequired(pullRequestNumber: $number)
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#;

pub(super) struct PolicySnapshot {
    pub(super) queue_recovery: Option<queue::RecoveryPolicy>,
    pub(super) pull_request_id: String,
    pub(super) is_in_merge_queue: bool,
    pub(super) auto_merge_enabled: bool,
    pub(super) state: SourceReviewState,
    pub(super) failed_job_ids: Vec<u64>,
    pub(super) is_merge_queue_enabled: bool,
    pub(super) head_update: Option<HeadUpdate>,
    pub(super) pull_request_ready: bool,
    pub(super) observed_required_checks: BTreeSet<(String, Option<u64>)>,
    /// Started required checks on the head of a conflicting pull request.
    pub(super) conflict_checks: Option<SourceChecks>,
    /// Failed jobs behind `conflict_checks`; their logs are read only on request.
    pub(super) conflict_failed_job_ids: Vec<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum BranchRuleWire {
    #[serde(rename = "required_status_checks")]
    RequiredStatusChecks { parameters: BranchChecksWire },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct BranchChecksWire {
    required_status_checks: Vec<BranchCheckWire>,
}

#[derive(Deserialize)]
struct BranchCheckWire {
    context: String,
    integration_id: Option<std::num::NonZeroU64>,
}

impl PolicySnapshot {
    pub(super) fn apply_branch_rules(&mut self, value: Value) -> Result<(), SourceDeliveryError> {
        let pages: Vec<Vec<BranchRuleWire>> = serde_json::from_value(value).map_err(|_| {
            SourceDeliveryError::api(None, "GitHub branch rules: invalid response schema")
        })?;
        if pages.is_empty() {
            return Err(SourceDeliveryError::api(
                None,
                "GitHub returned no branch-rule pages",
            ));
        }
        for rule in pages.into_iter().flatten() {
            let BranchRuleWire::RequiredStatusChecks { parameters } = rule else {
                continue;
            };
            for check in parameters.required_status_checks {
                if check.context.trim().is_empty() {
                    return Err(SourceDeliveryError::api(
                        None,
                        "GitHub returned an empty required check context",
                    ));
                }
                let observed = self.observed_required_checks.iter().any(|(name, source)| {
                    name == &check.context
                        && check
                            .integration_id
                            .is_none_or(|id| Some(id.get()) == *source)
                });
                if !observed {
                    self.state = SourceReviewState::Open {
                        checks: SourceChecks::Pending,
                    };
                    self.pull_request_ready = false;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn branch_rules_arguments(
    review: &SourceReviewReceipt,
) -> Result<Vec<String>, SourceDeliveryError> {
    if !crate::source_code_provider::valid_git_branch(&review.target_branch) {
        return Err(SourceDeliveryError::Rejected);
    }
    let branch: String =
        url::form_urlencoded::byte_serialize(review.target_branch.as_bytes()).collect();
    Ok(vec![
        format!(
            "repos/{}/rules/branches/{branch}?per_page=100",
            review.repository
        ),
        "--method".to_owned(),
        "GET".to_owned(),
        "--paginate".to_owned(),
        "--slurp".to_owned(),
    ])
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct HeadUpdate(pub(super) String);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct PullRequestPolicyWire {
    id: String,
    number: u64,
    state: String,
    merged: bool,
    merge_commit: Option<RevisionWire>,
    mergeable: String,
    merge_state_status: String,
    review_decision: Option<String>,
    is_draft: bool,
    is_in_merge_queue: bool,
    is_merge_queue_enabled: bool,
    auto_merge_request: Option<Value>,
    base_ref_name: String,
    base_ref: RefWire,
    head_ref_name: String,
    head_ref_oid: String,
    commits: CommitConnectionWire,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct RefWire {
    name: String,
    target: RevisionWire,
    compare: Option<ComparisonWire>,
    ref_update_rule: Option<RefUpdateRuleWire>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct ComparisonWire {
    behind_by: u64,
    base_target: RevisionWire,
    head_target: RevisionWire,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct RefUpdateRuleWire {
    required_approving_review_count: u64,
    required_status_check_contexts: Option<Vec<Option<String>>>,
    requires_code_owner_reviews: bool,
    requires_conversation_resolution: bool,
    requires_linear_history: bool,
    requires_signatures: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct RevisionWire {
    oid: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct CommitConnectionWire {
    nodes: Vec<CommitNodeWire>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct CommitNodeWire {
    commit: CommitWire,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct CommitWire {
    status_check_rollup: Option<StatusCheckRollupWire>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct StatusCheckRollupWire {
    contexts: CheckContextConnectionWire,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct CheckContextConnectionWire {
    page_info: PageInfoWire,
    nodes: Vec<CheckContextWire>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct PageInfoWire {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "__typename")]
enum CheckContextWire {
    CheckRun {
        name: String,
        status: String,
        conclusion: Option<String>,
        #[serde(rename = "detailsUrl")]
        details_url: Option<String>,
        #[serde(rename = "databaseId")]
        database_id: Option<u64>,
        #[serde(rename = "checkSuite")]
        check_suite: Option<CheckSuiteWire>,
        #[serde(rename = "isRequired")]
        is_required: bool,
    },
    StatusContext {
        context: String,
        state: String,
        description: Option<String>,
        #[serde(rename = "targetUrl")]
        target_url: Option<String>,
        #[serde(rename = "isRequired")]
        is_required: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct CheckSuiteWire {
    app: Option<CheckAppWire>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct CheckAppWire {
    database_id: Option<u64>,
}

#[derive(Deserialize)]
struct QueryPageWire {
    data: QueryDataWire,
}

#[derive(Deserialize)]
struct QueryDataWire {
    repository: Option<RepositoryPolicyWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepositoryPolicyWire {
    name_with_owner: String,
    pull_request: Option<PullRequestPolicyWire>,
}

#[cfg(test)]
pub(super) fn query_arguments(
    review: &SourceReviewReceipt,
) -> Result<Vec<String>, SourceDeliveryError> {
    let mut arguments = review_query_arguments(review, POLICY_QUERY)?;
    arguments.extend([
        "-f".to_owned(),
        format!("head={}", review.head_revision),
        "-f".to_owned(),
        format!("branch={}", review.target_branch),
    ]);
    Ok(arguments)
}

pub(super) fn classify_policy(
    value: Value,
    review: &SourceReviewReceipt,
) -> Result<PolicySnapshot, SourceDeliveryError> {
    if value
        .as_array()
        .is_some_and(|pages| pages.iter().any(|page| page.get("errors").is_some()))
    {
        return Err(SourceDeliveryError::api(
            None,
            "GitHub returned incomplete delivery policy",
        ));
    }
    let queue_recovery = queue::recovery_policy(&value, review)?;
    let pages: Vec<QueryPageWire> = serde_json::from_value(value).map_err(|_| {
        SourceDeliveryError::api(None, "GitHub delivery policy: invalid response schema")
    })?;
    let first = pages.first().ok_or_else(|| {
        SourceDeliveryError::Rejected.with_context("GitHub delivery policy: no policy pages")
    })?;
    let first_repository = first.data.repository.as_ref().ok_or_else(|| {
        SourceDeliveryError::Rejected.with_context("GitHub delivery policy: repository is missing")
    })?;
    let first_pull_request = require_identity(first_repository, review)?.clone();
    let (contexts, complete) = collect_contexts(&pages, review, first_repository)?;
    if !complete {
        return Ok(waiting_snapshot());
    }
    let mut snapshot = match terminal_snapshot(&first_pull_request)? {
        Some(snapshot) => snapshot,
        None => classify_snapshot(&first_pull_request, &contexts),
    };
    if snapshot.state == SourceReviewState::Conflict {
        let (checks, failed_job_ids) = conflict_checks(&first_pull_request, &contexts);
        snapshot.conflict_checks = Some(checks);
        snapshot.conflict_failed_job_ids = failed_job_ids;
    }
    snapshot.queue_recovery = queue_recovery;
    Ok(snapshot)
}

fn collect_contexts(
    pages: &[QueryPageWire],
    review: &SourceReviewReceipt,
    first_repository: &RepositoryPolicyWire,
) -> Result<(Vec<CheckContextWire>, bool), SourceDeliveryError> {
    let mut contexts = Vec::new();
    let mut complete = true;
    let mut cursors = BTreeSet::new();

    for (index, page) in pages.iter().enumerate() {
        let repository = page.data.repository.as_ref().ok_or_else(|| {
            SourceDeliveryError::Rejected
                .with_context("GitHub delivery policy: repository is missing on a policy page")
        })?;
        let pull_request = require_identity(repository, review)?;
        complete &= page_policy_is_stable(first_repository, pull_request)?;
        let Some(page_contexts) = check_contexts(pull_request)? else {
            complete &= pages.len() == 1;
            continue;
        };
        complete &= page_is_complete(page_contexts, index, pages.len(), &mut cursors);
        contexts.extend(page_contexts.nodes.iter().cloned());
    }
    Ok((contexts, complete))
}

fn page_policy_is_stable(
    first_repository: &RepositoryPolicyWire,
    pull_request: &PullRequestPolicyWire,
) -> Result<bool, SourceDeliveryError> {
    let first_pull_request = first_repository.pull_request.as_ref().ok_or_else(|| {
        SourceDeliveryError::Rejected
            .with_context("GitHub delivery policy: PR is missing on the first policy page")
    })?;
    Ok(same_policy(first_pull_request, pull_request))
}

fn page_is_complete(
    contexts: &CheckContextConnectionWire,
    index: usize,
    page_count: usize,
    cursors: &mut BTreeSet<String>,
) -> bool {
    let pagination_matches = contexts.page_info.has_next_page != (index + 1 == page_count);
    match contexts.page_info.end_cursor.as_ref() {
        Some(cursor) => pagination_matches && cursors.insert(cursor.clone()),
        None => pagination_matches && !contexts.page_info.has_next_page,
    }
}

pub(super) fn queue_check_failures(
    value: Value,
) -> Result<Option<(String, Vec<u64>)>, SourceDeliveryError> {
    let contexts: Vec<CheckContextWire> = serde_json::from_value(value).map_err(|_| {
        SourceDeliveryError::Rejected
            .with_context("GitHub queue checks: invalid check-context response")
    })?;
    let evidence = classify_required_checks(&contexts);
    Ok((!evidence.failures.is_empty()).then(|| {
        (
            failure_diagnostic(evidence.failures),
            evidence.failed_job_ids,
        )
    }))
}

pub(super) fn include_check_logs(snapshot: &mut PolicySnapshot, logs: &[(u64, JobLog)]) {
    let SourceReviewState::Open {
        checks: SourceChecks::Failed { diagnostic },
    } = &mut snapshot.state
    else {
        return;
    };
    include_job_logs(diagnostic, "GitHub Actions", logs);
}

/// The same enrichment for a conflicting pull request, requested only by delivery that accepts it.
pub(super) fn include_conflict_check_logs(snapshot: &mut PolicySnapshot, logs: &[(u64, JobLog)]) {
    if let (SourceReviewState::Conflict, Some(SourceChecks::Failed { diagnostic })) =
        (&snapshot.state, &mut snapshot.conflict_checks)
    {
        include_job_logs(diagnostic, "GitHub Actions", logs);
    }
}

fn require_identity<'a>(
    repository: &'a RepositoryPolicyWire,
    review: &SourceReviewReceipt,
) -> Result<&'a PullRequestPolicyWire, SourceDeliveryError> {
    let pull_request = repository.pull_request.as_ref().ok_or_else(|| {
        SourceDeliveryError::Rejected.with_context("GitHub delivery policy: PR is missing")
    })?;
    let comparison = pull_request.base_ref.compare.as_ref();
    // Report field names, never untrusted response values or caller credentials.
    for (valid, reason) in [
        (
            valid_revision(&pull_request.base_ref.target.oid),
            "base revision is invalid",
        ),
        (
            comparison.is_none_or(|c| valid_revision(&c.base_target.oid)),
            "comparison base revision is invalid",
        ),
        (
            comparison.is_none_or(|c| c.base_target == pull_request.base_ref.target),
            "comparison base differs from the observed base revision",
        ),
        (
            comparison.is_none_or(|c| c.head_target.oid == review.head_revision),
            "comparison head differs from the reviewed revision",
        ),
        (!pull_request.id.trim().is_empty(), "PR node ID is empty"),
        (
            repository.name_with_owner == review.repository,
            "repository differs from the reviewed repository",
        ),
        (
            pull_request.number.to_string() == review.review_id,
            "PR number differs from the reviewed PR",
        ),
        (
            pull_request.base_ref_name == review.target_branch,
            "base branch differs from the reviewed target",
        ),
        (
            pull_request.base_ref.name == review.target_branch,
            "base ref name differs from the reviewed target",
        ),
        (
            pull_request.head_ref_name == review.head_branch,
            "head branch differs from the reviewed branch",
        ),
        (
            pull_request.head_ref_oid == review.head_revision,
            "head revision differs from the reviewed revision",
        ),
    ] {
        if !valid {
            return Err(SourceDeliveryError::Rejected
                .with_context(format!("GitHub delivery policy: {reason}")));
        }
    }
    Ok(pull_request)
}

fn same_policy(left: &PullRequestPolicyWire, right: &PullRequestPolicyWire) -> bool {
    (
        &left.id,
        left.number,
        &left.state,
        left.merged,
        &left.merge_commit,
        &left.mergeable,
        &left.merge_state_status,
        &left.review_decision,
        left.is_draft,
        left.is_in_merge_queue,
        left.is_merge_queue_enabled,
        (&left.base_ref, &left.auto_merge_request),
    ) == (
        &right.id,
        right.number,
        &right.state,
        right.merged,
        &right.merge_commit,
        &right.mergeable,
        &right.merge_state_status,
        &right.review_decision,
        right.is_draft,
        right.is_in_merge_queue,
        right.is_merge_queue_enabled,
        (&right.base_ref, &right.auto_merge_request),
    )
}

fn check_contexts(
    pull_request: &PullRequestPolicyWire,
) -> Result<Option<&CheckContextConnectionWire>, SourceDeliveryError> {
    let [commit] = pull_request.commits.nodes.as_slice() else {
        return Err(SourceDeliveryError::Rejected
            .with_context("GitHub delivery policy: expected exactly one head commit"));
    };
    Ok(commit
        .commit
        .status_check_rollup
        .as_ref()
        .map(|rollup| &rollup.contexts))
}

/// GitHub runs no `pull_request` workflow for a conflicting pull request, so an expected
/// required context that never reported counts as not started, never as pending.
fn conflict_checks(
    pull_request: &PullRequestPolicyWire,
    contexts: &[CheckContextWire],
) -> (SourceChecks, Vec<u64>) {
    let evidence = classify_required_checks(contexts);
    if !evidence.failures.is_empty() {
        let diagnostic = failure_diagnostic(evidence.failures);
        return (SourceChecks::Failed { diagnostic }, evidence.failed_job_ids);
    }
    let checks = match evidence.checks {
        RequiredChecks::Pending => SourceChecks::Pending,
        RequiredChecks::Passed if !required_context_is_missing(pull_request, contexts) => {
            SourceChecks::Passed
        }
        RequiredChecks::Passed | RequiredChecks::Absent => SourceChecks::NotRequired,
    };
    (checks, Vec::new())
}

fn classify_snapshot(
    pull_request: &PullRequestPolicyWire,
    contexts: &[CheckContextWire],
) -> PolicySnapshot {
    let mut evidence = classify_required_checks(contexts);
    if required_context_is_missing(pull_request, contexts) {
        evidence.checks = RequiredChecks::Pending;
    }
    if !evidence.failures.is_empty() {
        return PolicySnapshot {
            queue_recovery: None,
            pull_request_id: pull_request.id.clone(),
            is_in_merge_queue: pull_request.is_in_merge_queue,
            auto_merge_enabled: pull_request.auto_merge_request.is_some(),
            state: SourceReviewState::Open {
                checks: SourceChecks::Failed {
                    diagnostic: failure_diagnostic(evidence.failures),
                },
            },
            failed_job_ids: evidence.failed_job_ids,
            is_merge_queue_enabled: pull_request.is_merge_queue_enabled,
            head_update: head_update(pull_request),
            pull_request_ready: false,
            observed_required_checks: BTreeSet::new(),
            conflict_checks: None,
            conflict_failed_job_ids: Vec::new(),
        };
    }
    let policy_ready = merge_gate_ready(pull_request) || pull_request_ready(pull_request);
    let checks = match (policy_ready, evidence.checks) {
        (true, RequiredChecks::Absent) => SourceChecks::NotRequired,
        (true, RequiredChecks::Passed) => SourceChecks::Passed,
        _ => SourceChecks::Pending,
    };
    let pull_request_ready =
        !matches!(evidence.checks, RequiredChecks::Pending) && pull_request_ready(pull_request);
    PolicySnapshot {
        queue_recovery: None,
        pull_request_id: pull_request.id.clone(),
        is_in_merge_queue: pull_request.is_in_merge_queue,
        auto_merge_enabled: pull_request.auto_merge_request.is_some(),
        state: SourceReviewState::Open { checks },
        failed_job_ids: Vec::new(),
        is_merge_queue_enabled: pull_request.is_merge_queue_enabled,
        head_update: head_update(pull_request),
        pull_request_ready,
        observed_required_checks: contexts
            .iter()
            .filter(|context| context.is_required())
            .map(|context| (context.name().to_owned(), context.integration_id()))
            .collect(),
        conflict_checks: None,
        conflict_failed_job_ids: Vec::new(),
    }
}

fn required_context_is_missing(
    pull_request: &PullRequestPolicyWire,
    contexts: &[CheckContextWire],
) -> bool {
    let Some(required) = pull_request
        .base_ref
        .ref_update_rule
        .as_ref()
        .and_then(|rule| rule.required_status_check_contexts.as_ref())
    else {
        return false;
    };
    let observed = contexts
        .iter()
        .filter(|context| context.is_required())
        .map(CheckContextWire::name)
        .collect::<BTreeSet<_>>();
    required
        .iter()
        .flatten()
        .filter(|name| !name.is_empty())
        .any(|name| !observed.contains(name.as_str()))
}

fn head_update(pull_request: &PullRequestPolicyWire) -> Option<HeadUpdate> {
    (!pull_request.is_merge_queue_enabled
        && !pull_request.is_draft
        && !pull_request.is_in_merge_queue
        && pull_request.mergeable == "MERGEABLE"
        && (pull_request.merge_state_status == "BEHIND"
            || pull_request
                .base_ref
                .compare
                .as_ref()
                .is_some_and(|comparison| comparison.behind_by > 0)))
    .then(|| HeadUpdate(pull_request.id.clone()))
}

fn merge_gate_ready(pull_request: &PullRequestPolicyWire) -> bool {
    let state_ready = matches!(
        pull_request.merge_state_status.as_str(),
        "BEHIND" | "CLEAN" | "HAS_HOOKS" | "UNSTABLE"
    );
    !pull_request.is_draft
        && !pull_request.is_in_merge_queue
        && (pull_request.is_merge_queue_enabled
            || pull_request.base_ref.compare.is_some()
                && pull_request.mergeable == "MERGEABLE"
                && state_ready)
}

fn terminal_snapshot(
    pull_request: &PullRequestPolicyWire,
) -> Result<Option<PolicySnapshot>, SourceDeliveryError> {
    if pull_request.merged {
        return merged_snapshot(pull_request).map(Some);
    }
    let state = match pull_request.state.as_str() {
        "CLOSED" => Some(SourceReviewState::Closed),
        "OPEN" if pull_request.mergeable == "CONFLICTING" => Some(SourceReviewState::Conflict),
        "OPEN" if pull_request.merge_state_status == "DIRTY" => Some(SourceReviewState::Conflict),
        "OPEN" => None,
        _ => {
            return Err(SourceDeliveryError::Rejected
                .with_context("GitHub delivery policy: unrecognized PR state"));
        }
    };
    Ok(state.map(|state| PolicySnapshot {
        queue_recovery: None,
        pull_request_id: pull_request.id.clone(),
        is_in_merge_queue: pull_request.is_in_merge_queue,
        auto_merge_enabled: pull_request.auto_merge_request.is_some(),
        state,
        failed_job_ids: Vec::new(),
        is_merge_queue_enabled: false,
        head_update: None,
        pull_request_ready: false,
        observed_required_checks: BTreeSet::new(),
        conflict_checks: None,
        conflict_failed_job_ids: Vec::new(),
    }))
}

fn merged_snapshot(
    pull_request: &PullRequestPolicyWire,
) -> Result<PolicySnapshot, SourceDeliveryError> {
    let merge_revision = pull_request
        .merge_commit
        .as_ref()
        .ok_or_else(|| {
            SourceDeliveryError::Rejected
                .with_context("GitHub delivery policy: merge revision is missing")
        })?
        .oid
        .clone();
    if !valid_revision(&merge_revision) {
        return Err(SourceDeliveryError::Rejected
            .with_context("GitHub delivery policy: merge revision is invalid"));
    }
    (pull_request.state == "MERGED")
        .then_some(PolicySnapshot {
            queue_recovery: None,
            pull_request_id: pull_request.id.clone(),
            is_in_merge_queue: pull_request.is_in_merge_queue,
            auto_merge_enabled: pull_request.auto_merge_request.is_some(),
            state: SourceReviewState::Merged { merge_revision },
            failed_job_ids: Vec::new(),
            is_merge_queue_enabled: false,
            head_update: None,
            pull_request_ready: false,
            observed_required_checks: BTreeSet::new(),
            conflict_checks: None,
            conflict_failed_job_ids: Vec::new(),
        })
        .ok_or_else(|| {
            SourceDeliveryError::Rejected
                .with_context("GitHub delivery policy: merged PR state is inconsistent")
        })
}

fn pull_request_ready(pull_request: &PullRequestPolicyWire) -> bool {
    !pull_request.is_draft
        && !pull_request.is_in_merge_queue
        && pull_request.mergeable == "MERGEABLE"
        && (pull_request.is_merge_queue_enabled || pull_request.base_ref.compare.is_some())
        && pull_request.merge_state_status == "BLOCKED"
        && matches!(
            pull_request.review_decision.as_deref(),
            Some("REVIEW_REQUIRED" | "CHANGES_REQUESTED")
        )
        && approval_handoff_policy_ready(&pull_request.base_ref)
}

fn approval_handoff_policy_ready(base_ref: &RefWire) -> bool {
    let Some(rule) = base_ref.ref_update_rule.as_ref() else {
        return false;
    };
    (rule.required_approving_review_count > 0 || rule.requires_code_owner_reviews)
        && !rule.requires_conversation_resolution
        && !rule.requires_linear_history
        && !rule.requires_signatures
}

fn waiting_snapshot() -> PolicySnapshot {
    PolicySnapshot {
        queue_recovery: None,
        pull_request_id: String::new(),
        is_in_merge_queue: false,
        auto_merge_enabled: false,
        state: SourceReviewState::Open {
            checks: SourceChecks::Pending,
        },
        failed_job_ids: Vec::new(),
        is_merge_queue_enabled: false,
        head_update: None,
        pull_request_ready: false,
        observed_required_checks: BTreeSet::new(),
        conflict_checks: None,
        conflict_failed_job_ids: Vec::new(),
    }
}
