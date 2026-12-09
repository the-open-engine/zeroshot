use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

use super::*;

const UPDATE_HEAD_MUTATION: &str = r#"
mutation($pullRequestId: ID!, $expectedHeadOid: GitObjectID!) {
  updatePullRequestBranch(input: {
    pullRequestId: $pullRequestId
    expectedHeadOid: $expectedHeadOid
    updateMethod: MERGE
  }) {
    pullRequest {
      id
      number
      repository { nameWithOwner }
      baseRefName
      headRefName
      headRefOid
    }
  }
}
"#;

#[path = "head/reconcile.rs"]
mod reconcile;
pub(super) use reconcile::reconcile;

const MAX_GIT_OUTPUT_BYTES: usize = 4 * 1_024;

#[derive(Deserialize)]
struct UpdateHeadWire {
    data: UpdateHeadDataWire,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateHeadDataWire {
    update_pull_request_branch: Option<UpdateHeadPayloadWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateHeadPayloadWire {
    pull_request: Option<UpdatedPullRequestWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdatedPullRequestWire {
    id: String,
    number: u64,
    repository: UpdatedRepositoryWire,
    base_ref_name: String,
    head_ref_name: String,
    head_ref_oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdatedRepositoryWire {
    name_with_owner: String,
}

#[derive(Clone, Copy)]
struct HeadUpdateContext<'a> {
    authority: &'a GhCliDeliveryAuthority,
    workspace: &'a Path,
    credential: SourceDeliveryCredential<'a>,
}

pub(super) struct HeadUpdateRequest<'a> {
    pub(super) workspace: &'a Path,
    pub(super) review: &'a SourceReviewReceipt,
    pub(super) pull_request_id: &'a str,
}

pub(super) async fn update_review_head(
    authority: &GhCliDeliveryAuthority,
    request: HeadUpdateRequest<'_>,
    credential: SourceDeliveryCredential<'_>,
) -> Result<SourceReviewReceipt, SourceDeliveryError> {
    let context = HeadUpdateContext {
        authority,
        workspace: request.workspace,
        credential,
    };
    require_local_head(context, &request.review.head_revision).await?;
    let value = context
        .authority
        .mutation(
            (UPDATE_HEAD_MUTATION, "updatePullRequestBranch"),
            &update_variables(request.pull_request_id, &request.review.head_revision),
            context.credential,
        )
        .await
        .map_err(|failure| failure.error.with_context("GitHub update review head"))?;
    updated_receipt(value, request.review, request.pull_request_id)
}

pub(super) async fn synchronize_review_head(
    authority: &GhCliDeliveryAuthority,
    request: SourceHeadSynchronization<'_>,
    credential: SourceDeliveryCredential<'_>,
) -> Result<(), SourceDeliveryError> {
    adopt_local_head(
        HeadUpdateContext {
            authority,
            workspace: request.workspace,
            credential,
        },
        request.previous,
        request.updated,
    )
    .await
}

fn update_variables(pull_request_id: &str, expected_head: &str) -> Value {
    json!({"pullRequestId": pull_request_id, "expectedHeadOid": expected_head})
}

fn updated_receipt(
    value: Value,
    previous: &SourceReviewReceipt,
    pull_request_id: &str,
) -> Result<SourceReviewReceipt, SourceDeliveryError> {
    let wire: UpdateHeadWire = serde_json::from_value(value).map_err(|_| {
        SourceDeliveryError::Rejected
            .with_context("GitHub update review head: invalid response schema")
    })?;
    let updated = wire
        .data
        .update_pull_request_branch
        .ok_or_else(|| {
            SourceDeliveryError::Rejected
                .with_context("GitHub update review head: mutation payload is missing")
        })?
        .pull_request
        .ok_or_else(|| {
            SourceDeliveryError::Rejected.with_context("GitHub update review head: PR is missing")
        })?;
    let receipt = SourceReviewReceipt {
        review_id: updated.number.to_string(),
        repository: updated.repository.name_with_owner,
        target_branch: updated.base_ref_name,
        head_branch: updated.head_ref_name,
        head_revision: updated.head_ref_oid,
    };
    for (valid, reason) in [
        (updated.id == pull_request_id, "PR node ID differs"),
        (receipt.review_id == previous.review_id, "PR number differs"),
        (
            receipt.repository == previous.repository,
            "repository differs",
        ),
        (
            receipt.target_branch == previous.target_branch,
            "base branch differs",
        ),
        (
            receipt.head_branch == previous.head_branch,
            "head branch differs",
        ),
        (
            valid_revision(&receipt.head_revision),
            "head revision is invalid",
        ),
        (
            receipt.head_revision != previous.head_revision,
            "head revision is unchanged",
        ),
    ] {
        if !valid {
            return Err(SourceDeliveryError::Rejected
                .with_context(format!("GitHub update review head: {reason}")));
        }
    }
    Ok(receipt)
}

async fn require_local_head(
    context: HeadUpdateContext<'_>,
    expected: &str,
) -> Result<(), SourceDeliveryError> {
    let mut head = head_command(context).await?;
    head.args(["rev-parse", "HEAD"]);
    let head = git_output(head).await?;
    let mut status = head_command(context).await?;
    status.args(["status", "--porcelain=v1", "--untracked-files=all"]);
    let status = git_output(status).await?;
    if head.stdout().trim() == expected && status.stdout().is_empty() {
        return Ok(());
    }
    Err(SourceDeliveryError::repairable(format!(
        "Local Git state cannot adopt the authorized head: expected HEAD {expected}, actual HEAD {}\n\
             git status --porcelain=v1 --untracked-files=all:\n{}",
        head.diagnostic().stdout.trim(),
        status.diagnostic().stdout,
    )))
}

async fn adopt_local_head(
    context: HeadUpdateContext<'_>,
    previous: &SourceReviewReceipt,
    updated: &SourceReviewReceipt,
) -> Result<(), SourceDeliveryError> {
    if !local_transition_required(context, previous, updated).await? {
        return Ok(());
    }
    fetch_head(context, previous, updated).await?;
    adopt_fetched_head(context, (previous, updated)).await
}

async fn fetch_head(
    context: HeadUpdateContext<'_>,
    previous: &SourceReviewReceipt,
    updated: &SourceReviewReceipt,
) -> Result<(), SourceDeliveryError> {
    context
        .authority
        .git_transport(context.workspace, &previous.repository)
        .fetch_exact(
            &updated.head_revision,
            context
                .credential
                .with_github_git_token(context.credential.expose()),
        )
        .await
}

async fn adopt_fetched_head(
    context: HeadUpdateContext<'_>,
    transition: (&SourceReviewReceipt, &SourceReviewReceipt),
) -> Result<(), SourceDeliveryError> {
    let (previous, updated) = transition;
    if !local_transition_required(context, previous, updated).await? {
        return Ok(());
    }
    let mut ancestor = head_command(context).await?;
    ancestor.args([
        "merge-base",
        "--is-ancestor",
        &previous.head_revision,
        &updated.head_revision,
    ]);
    let (ancestor, deadline) = ancestor.into_parts();
    bounded_status(ancestor, deadline).await?;
    let mut fast_forward = head_command(context).await?;
    fast_forward.args(["merge", "--ff-only", &updated.head_revision]);
    let (fast_forward, deadline) = fast_forward.into_parts();
    bounded_status(fast_forward, deadline).await?;
    require_local_head(context, &updated.head_revision).await
}

async fn local_transition_required(
    context: HeadUpdateContext<'_>,
    previous: &SourceReviewReceipt,
    updated: &SourceReviewReceipt,
) -> Result<bool, SourceDeliveryError> {
    if require_local_head(context, &updated.head_revision)
        .await
        .is_ok()
    {
        return Ok(false);
    }
    require_local_head(context, &previous.head_revision).await?;
    Ok(true)
}

/// Workspace Git output within what confinement left of the API deadline.
async fn git_output(command: ConfinedCommand) -> Result<GitCommandOutput, SourceDeliveryError> {
    let (mut command, deadline) = command.into_parts();
    bounded_git_output(&mut command, deadline, MAX_GIT_OUTPUT_BYTES).await
}

#[cfg(test)]
#[path = "head/tests.rs"]
mod tests;

async fn head_command(
    context: HeadUpdateContext<'_>,
) -> Result<ConfinedCommand, crate::source_code_provider::GitCommandFailure> {
    git_command(context.authority, context.workspace, context.credential).await
}
