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

#[cfg(all(test, unix))]
#[path = "target_tests.rs"]
mod tests;
