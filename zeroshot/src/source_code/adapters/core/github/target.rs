//! Observe the exact GitHub target ref and find the candidate's shared Git history.
use super::wire::reference_revision;
use super::*;
use crate::source_code_provider::DeliveryTarget;

pub(super) async fn observe_review_base(
    authority: &GhCliDeliveryAuthority,
    workspace: &std::path::Path,
    target: &DeliveryTarget,
    credential: SourceDeliveryCredential<'_>,
) -> Result<Option<String>, SourceDeliveryError> {
    let reference = authority
        .read_reference(&target.repository, &target.target_branch, credential)
        .await?;
    let revision = reference_revision(reference, &target.target_branch)?;
    crate::native_v2_delivery::transport::observe_review_base(
        &authority.git_transport(workspace, &target.repository),
        workspace,
        &revision,
        credential.with_github_git_token(credential.expose()),
    )
    .await
}

pub(super) async fn prepare_review_head(
    authority: &GhCliDeliveryAuthority,
    request: &SourceConflictRequest,
    target_revision: &str,
    credential: SourceDeliveryCredential<'_>,
) -> Result<SourceHeadUpdateOutcome, SourceDeliveryError> {
    let review = &request.review;
    let (source, current_target) = tokio::try_join!(
        authority.read_reference(&review.repository, &review.head_branch, credential),
        authority.target_revision(review, credential),
    )?;
    if reference_revision(source, &review.head_branch)? != review.head_revision
        || current_target != target_revision
    {
        return Ok(SourceHeadUpdateOutcome::Pending);
    }
    let outcome = crate::native_v2_delivery::transport::integrate_review_target(
        &authority.git_transport(&request.workspace, &review.repository),
        request,
        target_revision,
        credential.with_github_git_token(credential.expose()),
    )
    .await?;
    Ok(match outcome {
        Some(outcome) => SourceHeadUpdateOutcome::Reconciled(outcome),
        None => SourceHeadUpdateOutcome::Pending,
    })
}

#[cfg(all(test, unix))]
#[path = "target_tests.rs"]
mod tests;
