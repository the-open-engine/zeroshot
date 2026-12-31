use std::time::Duration;
use tokio::process::Command;
use crate::source_code_provider::*;
use crate::native_v2_delivery::command::{
    capture, capture_sensitive, delivery_identity, identity_configuration,
};
use super::GitTransport;

pub(super) async fn bounded_status(
    mut command: Command,
    deadline: Duration,
) -> Result<(), SourceDeliveryError> {
    capture(&mut command, deadline).await?.require_success()?;
    Ok(())
}

pub(super) async fn bounded_git_output(
    command: &mut Command,
    deadline: Duration,
    maximum: usize,
) -> Result<String, SourceDeliveryError> {
    let output = capture_sensitive(command, deadline, &[])
        .await?
        .require_success()?;
    if output.stdout_truncated() || output.stdout().len() > maximum {
        return Err(SourceDeliveryError::identity(
            "Git inspection exceeded its byte bound",
        ));
    }
    Ok(output.stdout().to_owned())
}

fn git_error(error: crate::native_v2_delivery::git::GitError) -> SourceDeliveryError {
    match error {
        crate::native_v2_delivery::git::GitError::Command(failure) => {
            SourceDeliveryError::Command(failure)
        }
        error => SourceDeliveryError::repairable(error.to_string()),
    }
}

#[derive(Clone, Copy)]
struct TargetContext<'a> {
    transport: &'a GitTransport,
    workspace: &'a std::path::Path,
}

pub(crate) async fn observe_review_base(
    transport: &GitTransport,
    workspace: &std::path::Path,
    target_revision: &str,
    credential: SourceDeliveryCredential<'_>,
) -> Result<Option<String>, SourceDeliveryError> {
    if !valid_git_revision(target_revision) {
        return Err(SourceDeliveryError::Rejected);
    }
    transport.fetch_exact(target_revision, credential).await?;
    let result = capture_sensitive(
        transport
            .command(workspace)
            .args(["merge-base", "--all", "HEAD", target_revision]),
        transport.config().deadline,
        &[],
    )
    .await?;
    if result.diagnostic().exit_status == Some(1) && result.stdout().is_empty() {
        let shallow = bounded_git_output(
            transport
                .command(workspace)
                .args(["rev-parse", "--is-shallow-repository"]),
            transport.config().deadline,
            16,
        )
        .await?;
        if shallow.trim() == "true" {
            return Ok(None);
        }
        return Err(SourceDeliveryError::identity(
            "the candidate and target have no common Git history",
        ));
    }
    let result = result.require_success()?;
    let mut revisions = result.stdout().lines();
    let first = revisions
        .next()
        .filter(|revision| valid_git_revision(revision));
    if result.stdout_truncated()
        || !result.stdout_valid_utf8()
        || first.is_none()
        || !revisions.clone().all(valid_git_revision)
    {
        return Err(SourceDeliveryError::identity(
            "Git comparison base could not be verified",
        ));
    }
    Ok(first
        .filter(|_| revisions.next().is_none())
        .map(str::to_owned))
}

/// Integrates a forge-required target update into the exact clean published review head.
pub(crate) async fn integrate_review_target(
    transport: &GitTransport,
    request: &SourceConflictRequest,
    target_revision: &str,
    credential: SourceDeliveryCredential<'_>,
) -> Result<Option<SourceConflictOutcome>, SourceDeliveryError> {
    let review_head = &request.review.head_revision;
    if !valid_git_revision(target_revision) || !valid_git_revision(review_head) {
        return Err(SourceDeliveryError::Rejected);
    }
    transport.fetch_exact(target_revision, credential).await?;
    super::conflict::require_clean_review_head(transport, request).await?;
    let context = TargetContext {
        transport,
        workspace: &request.workspace,
    };
    if is_ancestor(context, target_revision, review_head).await? {
        return Ok(None);
    }
    configure_delivery_identity(transport).await?;
    merge_target(context, target_revision, review_head)
        .await
        .map(Some)
}

async fn merge_target(
    context: TargetContext<'_>,
    target_revision: &str,
    candidate: &str,
) -> Result<SourceConflictOutcome, SourceDeliveryError> {
    let mut command = local_command(context);
    let [name, email] = identity_configuration(context.transport.commit_identity());
    command.args([
        "-c",
        "rerere.enabled=false",
        "-c",
        &name,
        "-c",
        &email,
        "merge",
        "--ff",
        "--no-squash",
        "--commit",
        "--no-edit",
        "--no-verify",
        target_revision,
    ]);
    let output = capture(&mut command, context.transport.config().deadline).await?;
    if output.exit_status == Some(0) {
        require_completed_integration(context, target_revision, candidate).await?;
        return Ok(SourceConflictOutcome::Integrated {
            target_revision: target_revision.to_owned(),
            diagnostic: format!(
                "trusted delivery integrated required target revision {target_revision}; \
                 review and test the resulting candidate before another delivery"
            ),
        });
    }
    if output.exit_status == Some(1)
        && has_exact_merge_heads(context, target_revision, candidate).await?
    {
        let conflicted_paths =
            super::conflict::conflicted_paths(context.transport, context.workspace).await?;
        if !conflicted_paths.is_empty() {
            return Ok(SourceConflictOutcome::Materialized(
                SourceConflictMaterialization {
                    target_revision: target_revision.to_owned(),
                    conflicted_paths,
                },
            ));
        }
    }
    Err(output.into())
}

async fn require_completed_integration(
    context: TargetContext<'_>,
    target_revision: &str,
    candidate: &str,
) -> Result<(), SourceDeliveryError> {
    let git = context.transport.workspace_git();
    let (head, dirty) = git
        .workspace_state(context.workspace)
        .await
        .map_err(git_error)?;
    if dirty
        || !is_ancestor(context, candidate, &head).await?
        || !is_ancestor(context, target_revision, &head).await?
    {
        return Err(SourceDeliveryError::repairable(
            "Git merge reported success without a clean, completed integration preserving both \
             the candidate and captured target ancestry; inspect the preserved workspace",
        ));
    }
    Ok(())
}

async fn has_exact_merge_heads(
    context: TargetContext<'_>,
    target_revision: &str,
    candidate: &str,
) -> Result<bool, SourceDeliveryError> {
    for (reference, expected) in [("HEAD", candidate), ("MERGE_HEAD", target_revision)] {
        let value = bounded_git_output(
            local_command(context).args(["rev-parse", "--verify", reference]),
            context.transport.config().deadline,
            128,
        )
        .await?;
        if value.trim() != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn is_ancestor(
    context: TargetContext<'_>,
    ancestor: &str,
    descendant: &str,
) -> Result<bool, SourceDeliveryError> {
    let output = capture(
        local_command(context).args(["merge-base", "--is-ancestor", ancestor, descendant]),
        context.transport.config().deadline,
    )
    .await?;
    if output.exit_status == Some(1) {
        return Ok(false);
    }
    output.require_success()?;
    Ok(true)
}

fn local_command(context: TargetContext<'_>) -> Command {
    context.transport.command(context.workspace)
}

pub(super) async fn configure_delivery_identity(
    transport: &GitTransport,
) -> Result<(), SourceDeliveryError> {
    // Local transport carries the invoking shell's context and uses a caller-owned checkout.
    // Its identity stays command-scoped, including in worktrees sharing that checkout's config.
    // Contained checkouts retain the identity handoff for subsequent conflict-repair commits.
    if transport.config().local_environment.is_some() {
        return Ok(());
    }
    let (name, email) = delivery_identity(transport.commit_identity());
    for (key, value) in [("user.name", name), ("user.email", email)] {
        let mut command = transport.command(&transport.config().workspace);
        command.args(["config", "--local", "--replace-all", key, value]);
        bounded_status(command, transport.config().deadline).await?;
    }
    Ok(())
}
