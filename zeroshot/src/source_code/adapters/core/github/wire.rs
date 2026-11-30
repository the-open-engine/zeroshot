use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
pub(super) struct PullRequestWire {
    number: u64,
    pub(super) title: Option<String>,
    pub(super) body: Option<String>,
    base: ReviewBranchWire,
    head: ReviewBranchWire,
}

#[derive(Deserialize)]
pub(super) struct IssueCommentWire {
    pub(super) body: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct IssueWire {
    pub(super) comments: u64,
}

#[derive(Deserialize)]
pub(super) struct GitReferenceWire {
    #[serde(rename = "ref")]
    reference: String,
    object: GitReferenceObjectWire,
}

#[derive(Deserialize)]
struct GitReferenceObjectWire {
    sha: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct ReviewBranchWire {
    #[serde(rename = "ref")]
    branch: String,
    pub(super) sha: String,
    repo: ReviewRepositoryWire,
}

#[derive(Deserialize)]
struct ReviewRepositoryWire {
    full_name: String,
}

pub(super) fn review_receipt(
    wire: PullRequestWire,
    request: &SourceReviewRequest,
) -> Result<SourceReviewReceipt, SourceDeliveryError> {
    let receipt = read_review_receipt(wire, &request.target, &request.head_branch)?;
    if receipt.head_revision != request.head_revision {
        return Err(SourceDeliveryError::review_head_not_visible());
    }
    Ok(receipt)
}

pub(super) fn read_review_receipt(
    wire: PullRequestWire,
    target: &super::super::DeliveryTarget,
    head_branch: &str,
) -> Result<SourceReviewReceipt, SourceDeliveryError> {
    let receipt = SourceReviewReceipt {
        review_id: wire.number.to_string(),
        repository: wire.base.repo.full_name,
        target_branch: wire.base.branch,
        head_branch: wire.head.branch,
        head_revision: wire.head.sha,
    };
    for (valid, reason) in [
        (
            receipt.repository == target.repository,
            "base repository differs from the delivery target",
        ),
        (
            receipt.target_branch == target.target_branch,
            "base branch differs from the delivery target",
        ),
        (
            receipt.head_branch == head_branch,
            "head branch differs from the run branch",
        ),
        (
            wire.head.repo.full_name == target.repository,
            "head repository differs from the delivery target",
        ),
        (wire.number != 0, "PR number is zero"),
        (
            valid_revision(&receipt.head_revision),
            "head revision is invalid",
        ),
    ] {
        if !valid {
            return Err(SourceDeliveryError::identity(format!(
                "GitHub read PR: {reason}"
            )));
        }
    }
    Ok(receipt)
}

pub(super) fn require_review_identity(
    wire: &PullRequestWire,
    review: &SourceReviewReceipt,
) -> Result<(), SourceDeliveryError> {
    for (valid, reason) in [
        (
            wire.number.to_string() == review.review_id,
            "PR number differs",
        ),
        (
            wire.base.repo.full_name == review.repository,
            "base repository differs",
        ),
        (
            wire.base.branch == review.target_branch,
            "base branch differs",
        ),
        (
            wire.head.repo.full_name == review.repository,
            "head repository differs",
        ),
        (
            wire.head.branch == review.head_branch,
            "head branch differs",
        ),
        (
            wire.head.sha == review.head_revision,
            "head revision differs",
        ),
    ] {
        if !valid {
            return Err(SourceDeliveryError::Rejected.with_context(format!(
                "GitHub verify PR identity: {reason} from the reviewed PR"
            )));
        }
    }
    Ok(())
}

pub(super) fn require_review_head(
    wire: GitReferenceWire,
    request: &SourceReviewRequest,
) -> Result<(), SourceDeliveryError> {
    if wire.reference != format!("refs/heads/{}", request.head_branch) {
        return Err(SourceDeliveryError::Rejected
            .with_context("GitHub confirm review head: ref name differs from the run branch"));
    }
    if wire.object.kind != "commit" {
        return Err(SourceDeliveryError::Rejected
            .with_context("GitHub confirm review head: ref object is not a commit"));
    }
    if wire.object.sha != request.head_revision {
        return Err(SourceDeliveryError::review_head_not_visible());
    }
    Ok(())
}

pub(super) fn reference_revision(
    wire: GitReferenceWire,
    branch: &str,
) -> Result<String, SourceDeliveryError> {
    for (valid, reason) in [
        (
            wire.reference == format!("refs/heads/{branch}"),
            "ref name differs from the requested branch",
        ),
        (wire.object.kind == "commit", "ref object is not a commit"),
        (valid_revision(&wire.object.sha), "ref revision is invalid"),
    ] {
        if !valid {
            return Err(
                SourceDeliveryError::Rejected.with_context(format!("GitHub read ref: {reason}"))
            );
        }
    }
    Ok(wire.object.sha)
}

#[cfg(test)]
#[path = "wire/tests.rs"]
mod tests;
