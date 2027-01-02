use std::path::{Component, Path};
use super::target::{bounded_status, bounded_git_output};
use super::GitTransport;
use crate::source_code_provider::*;
use crate::native_v2_delivery::command::{ConfinedCommand, identity_configuration};

const MAX_CONFLICT_PATH_OUTPUT_BYTES: usize = 6 * 1_024;

#[derive(Clone, Copy)]
struct ConflictContext<'a> {
    transport: &'a GitTransport,
    request: &'a SourceConflictRequest,
}

pub(crate) async fn materialize_conflict(
    transport: &GitTransport,
    request: &SourceConflictRequest,
    target_revision: &str,
    credential: SourceDeliveryCredential<'_>,
) -> Result<SourceConflictOutcome, SourceDeliveryError> {
    if !valid_git_revision(target_revision) {
        return Err(SourceDeliveryError::Rejected);
    }
    let context = ConflictContext { transport, request };
    require_clean_review_head(transport, request).await?;
    transport.fetch_exact(target_revision, credential).await?;
    require_commit(context, target_revision).await?;
    let merge_status = merge_target(context, target_revision).await?;
    let conflicted_paths = conflicted_paths(context.transport, &context.request.workspace).await?;
    if observation_changed(merge_status, &conflicted_paths) {
        restore_clean_review_head(context).await?;
        return Ok(SourceConflictOutcome::ObservationChanged);
    }
    require_materialized_state(context, target_revision, merge_status, &conflicted_paths).await?;
    Ok(SourceConflictOutcome::Materialized(
        SourceConflictMaterialization {
            target_revision: target_revision.to_owned(),
            conflicted_paths,
        },
    ))
}

fn observation_changed(merge_status: i32, conflicted_paths: &[String]) -> bool {
    merge_status == 0 && conflicted_paths.is_empty()
}

pub(super) async fn require_clean_review_head(
    transport: &GitTransport,
    request: &SourceConflictRequest,
) -> Result<(), SourceDeliveryError> {
    let context = ConflictContext { transport, request };
    let head = workspace_head(context).await?;
    let mut status = context
        .transport
        .workspace_command(&context.request.workspace)
        .await?;
    status.args(["status", "--porcelain=v1", "--untracked-files=all"]);
    let status = bounded_git_output(status, 1).await?;
    (head.trim() == context.request.review.head_revision && status.is_empty())
        .then_some(())
        .ok_or(SourceDeliveryError::Rejected)
}

async fn require_commit(
    context: ConflictContext<'_>,
    target_revision: &str,
) -> Result<(), SourceDeliveryError> {
    let mut command = context
        .transport
        .workspace_command(&context.request.workspace)
        .await?;
    command.args(["cat-file", "-e", &format!("{target_revision}^{{commit}}")]);
    bounded_status(command).await
}

async fn merge_target(
    context: ConflictContext<'_>,
    target_revision: &str,
) -> Result<i32, SourceDeliveryError> {
    super::target::configure_delivery_identity(context.transport).await?;
    let [name, email] = identity_configuration(context.transport.commit_identity());
    let mut command = context
        .transport
        .workspace_command(&context.request.workspace)
        .await?;
    command.args([
        "-c",
        "rerere.enabled=false",
        "-c",
        &name,
        "-c",
        &email,
        "merge",
        "--no-commit",
        "--no-ff",
        "--no-edit",
        target_revision,
    ]);
    bounded_exit_code(command).await
}

pub(super) async fn conflicted_paths(
    transport: &GitTransport,
    workspace: &Path,
) -> Result<Vec<String>, SourceDeliveryError> {
    let mut command = transport.workspace_command(workspace).await?;
    command.args(["diff", "--name-only", "--diff-filter=U", "-z"]);
    let output = bounded_git_output(command, MAX_CONFLICT_PATH_OUTPUT_BYTES).await?;
    if !output.is_empty() && !output.ends_with('\0') {
        return Err(SourceDeliveryError::repairable(
            "Git conflict path inspection returned malformed output after merge materialization",
        ));
    }
    output
        .split_terminator('\0')
        .map(|path| {
            let valid = !path.is_empty()
                && !Path::new(path).is_absolute()
                && Path::new(path)
                    .components()
                    .all(|component| matches!(component, Component::Normal(_)));
            valid
                .then(|| path.to_owned())
                .ok_or_else(|| {
                    SourceDeliveryError::repairable(
                        "Git conflict path inspection returned an unsafe path after merge materialization",
                    )
                })
        })
        .collect()
}

async fn require_materialized_state(
    context: ConflictContext<'_>,
    target_revision: &str,
    merge_status: i32,
    conflicted_paths: &[String],
) -> Result<(), SourceDeliveryError> {
    require_merge_result(merge_status, conflicted_paths)?;
    require_unchanged_head(context).await?;
    require_merge_head(context, target_revision).await
}

fn require_merge_result(
    merge_status: i32,
    conflicted_paths: &[String],
) -> Result<(), SourceDeliveryError> {
    if merge_status != 1 || conflicted_paths.is_empty() {
        return Err(SourceDeliveryError::repairable(
            "Git merge did not leave the exact expected conflict state",
        ));
    }
    Ok(())
}

async fn require_unchanged_head(context: ConflictContext<'_>) -> Result<(), SourceDeliveryError> {
    let head = workspace_head(context).await?;
    if head.trim() != context.request.review.head_revision {
        return Err(SourceDeliveryError::repairable(
            "Git merge changed the reviewed HEAD while materializing a conflict",
        ));
    }
    Ok(())
}

async fn restore_clean_review_head(
    context: ConflictContext<'_>,
) -> Result<(), SourceDeliveryError> {
    if merge_in_progress(context).await? {
        let mut command = context
            .transport
            .workspace_command(&context.request.workspace)
            .await?;
        command.args(["merge", "--abort"]);
        bounded_status(command).await?;
    }
    require_clean_review_head(context.transport, context.request).await
}

async fn merge_in_progress(context: ConflictContext<'_>) -> Result<bool, SourceDeliveryError> {
    let mut command = context
        .transport
        .workspace_command(&context.request.workspace)
        .await?;
    command.args(["rev-parse", "-q", "--verify", "MERGE_HEAD"]);
    match bounded_exit_code(command).await? {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(SourceDeliveryError::Rejected),
    }
}

async fn require_merge_head(
    context: ConflictContext<'_>,
    target_revision: &str,
) -> Result<(), SourceDeliveryError> {
    let mut command = context
        .transport
        .workspace_command(&context.request.workspace)
        .await?;
    command.args(["rev-parse", "-q", "--verify", "MERGE_HEAD"]);
    let merge_head = bounded_git_output(command, 128).await;
    merge_head
        .ok()
        .filter(|merge_head| merge_head.trim() == target_revision)
        .map(|_| ())
        .ok_or_else(|| {
            SourceDeliveryError::repairable(
                "Git merge did not retain the expected target revision in MERGE_HEAD",
            )
        })
}

async fn workspace_head(context: ConflictContext<'_>) -> Result<String, SourceDeliveryError> {
    let mut command = context
        .transport
        .workspace_command(&context.request.workspace)
        .await?;
    command.args(["rev-parse", "HEAD"]);
    bounded_git_output(command, 128).await
}

async fn bounded_exit_code(mut command: ConfinedCommand) -> Result<i32, SourceDeliveryError> {
    let output = command.capture().await?;
    match output.exit_status {
        Some(code @ (0 | 1)) => Ok(code),
        _ => Err(output.into()),
    }
}
