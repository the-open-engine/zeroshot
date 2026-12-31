//! SDK debug output includes the public run identity and omits host routing and actor subjects.

use crate::*;

macro_rules! public_debug {
    (($first:ident, $($rest:ident),+) $fields:tt) => {
        public_debug!($first $fields);
        $(public_debug!($rest $fields);)+
    };
    ($name:ident { $($field:ident),+ $(,)? }) => {
        impl std::fmt::Debug for $name {
            fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                output.debug_struct(stringify!($name))
                    $(.field(stringify!($field), &self.$field))+
                    .finish()
            }
        }
    };
}

public_debug!((HostedRunStatusResult, RunForceResult, RunStatusResult) {
    run_id, title, source, workspace, context_sources, size, at_cursor, status, controller,
    workspace_recovery, steering, delivery_status,
});
public_debug!((HostedRunWatchEventNotification, RunWatchEventNotification) {
    recorded_at, subscription_id, run_id, title, source, workspace, context_sources, size,
    cursor, status, delivery_status,
});
public_debug!(InboxEntry {
    request_id,
    run_id,
    node,
    created_at,
    expires_at,
    state
});
public_debug!(InboxShowParams { run_id, request_id });
public_debug!(InboxShowResult {
    run_id,
    node,
    created_at,
    request,
    state,
    answer,
    answer_unavailable,
    answered_by,
    answered_at,
});
public_debug!(RunAttachEventNotification {
    subscription_id,
    run_id,
    execution,
    event
});
public_debug!(RunAttachParams { run_id, execution });
public_debug!(RunAttachResult {
    subscription_id,
    run_id,
    execution
});
public_debug!((RunCheckpointsParams, RunVectorsParams) { run_id, after, limit });
public_debug!(RunCheckpointsResult {
    run_id,
    controller,
    checkpoints,
    next_after
});
public_debug!((RunDiscardWorkspaceParams, RunForceParams, RunResumeResult, RunStatusParams, RunSubmitResult, TargetRunReceipt) {
    run_id,
});
public_debug!(RunDiscardWorkspaceResult { run_id, discarded });
public_debug!(RunLogEventNotification {
    map_indices,
    subscription_id,
    run_id,
    cursor,
    timestamp,
    execution,
    record,
});
public_debug!(RunLogsParams {
    no_follow,
    tail,
    through_cursor,
    run_id,
    from_cursor,
    execution
});
public_debug!(RunResumeRequirementsParams { run_id, runtime });
public_debug!(RunSteerParams {
    run_id,
    node,
    mode,
    text
});
public_debug!(RunSteerResult { run_id, steer });
public_debug!(RunVectorParams { run_id, id });
public_debug!((RunVectorResult, RunVectorSummary) { id, run_id, created_at, content });
public_debug!(RunVectorsResult {
    run_id,
    vectors,
    next_after
});
public_debug!(RunWatchParams {
    run_id,
    from_cursor
});
public_debug!(WorkspaceRecovery {
    recoverable,
    connection_requirements
});
