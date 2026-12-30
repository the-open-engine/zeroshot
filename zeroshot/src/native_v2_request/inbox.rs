//! Fixed host-run inbox verifier and the authenticated host synchronization port values.
use std::collections::BTreeMap;

use openengine_cluster_protocol::{
    ContractValueError, EnumLabel, FieldName, IdempotencyKey, NonEmptyEnumSet, PayloadType,
    RecordField, RunId, UnixTimestampMillis, VectorId, WorkerOutcome,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const INBOX_WORKER_REF: &str = "builtin.request.inbox@1";
pub const DEFAULT_TIMEOUT_MILLIS: u64 = 7 * 24 * 60 * 60 * 1000;
pub const DEFAULT_IN_PLACE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

pub(crate) fn required_by(node: &openengine_cluster_protocol::GraphNode) -> bool {
    use openengine_cluster_protocol::GraphNode;
    (match node {
        GraphNode::Step(node) => node.worker.as_str() == INBOX_WORKER_REF,
        GraphNode::Verifier(node) => node.worker.as_str() == INBOX_WORKER_REF,
        _ => false,
    }) || openengine_cluster_server::graph_verifier::graph_node_children(node)
        .into_iter()
        .any(required_by)
}

pub fn input_schema() -> Result<PayloadType, ContractValueError> {
    record(&[("fromRunId", false)])
}

pub fn output_schema() -> Result<PayloadType, ContractValueError> {
    record(&[("runId", false), ("requestId", false)])
}

fn record(fields: &[(&str, bool)]) -> Result<PayloadType, ContractValueError> {
    Ok(PayloadType::Record {
        fields: fields
            .iter()
            .map(|(name, required)| {
                Ok((
                    FieldName::new(*name)?,
                    RecordField {
                        value_type: PayloadType::String,
                        required: *required,
                    },
                ))
            })
            .collect::<Result<_, ContractValueError>>()?,
    })
}

pub fn signal_labels() -> Result<BTreeMap<FieldName, NonEmptyEnumSet>, ContractValueError> {
    Ok(BTreeMap::from([(
        FieldName::new("inbox")?,
        NonEmptyEnumSet::new(vec![
            EnumLabel::new("received")?,
            EnumLabel::new("timeout")?,
        ])?,
    )]))
}

pub fn filter(input: &Value) -> Result<Option<RunId>, &'static str> {
    let object = input.as_object().ok_or("inbox input must be an object")?;
    if object.keys().any(|key| key != "fromRunId") {
        return Err("inbox input permits only fromRunId");
    }
    object
        .get("fromRunId")
        .map(|value| {
            let id = value.as_str().ok_or("fromRunId must be a logical run ID")?;
            let run = RunId::new(id);
            if !openengine_cluster_protocol::is_canonical_uuid_v7(&run) {
                return Err("fromRunId must be a canonical logical hosted run ID");
            }
            Ok(run)
        })
        .transpose()
}

pub fn outcome(outcome: &InboxWaitOutcome) -> Result<WorkerOutcome, ContractValueError> {
    let (label, output) = match outcome {
        InboxWaitOutcome::Received { run_id, request_id } => {
            ("received", json!({"runId":run_id,"requestId":request_id}))
        }
        InboxWaitOutcome::Timeout => ("timeout", json!({})),
        InboxWaitOutcome::Pending => {
            return Err(ContractValueError::Empty {
                kind: "inbox completion",
            });
        }
    };
    Ok(WorkerOutcome::Verifier {
        output,
        signals: BTreeMap::from([(FieldName::new("inbox")?, EnumLabel::new(label)?)]),
        diagnostic: json!({"message": format!("inbox {label}")}),
        artifacts: Vec::new(),
    })
}

/// The complete active frontier at a committed numeric ledger cut, including an empty frontier.
/// Host implementations derive recipient and writer generation from authenticated allocation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxWaitSync {
    pub ledger_cut: u64,
    pub active_holds: Vec<InboxWaitHold>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxWaitHold {
    pub occurrence_id: IdempotencyKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_run_id: Option<RunId>,
    pub entered_at: UnixTimestampMillis,
    pub warm_until: UnixTimestampMillis,
    pub due_at: UnixTimestampMillis,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxWaitSyncResult {
    pub accepted_cut: u64,
    pub outcomes: Vec<InboxWaitSelection>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxWaitSelection {
    pub occurrence_id: IdempotencyKey,
    #[serde(flatten)]
    pub outcome: InboxWaitOutcome,
}

impl<'de> Deserialize<'de> for InboxWaitSelection {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // A flattened internally tagged enum cannot enforce the outer record's unknown-field
        // checks. Decode the complete variants so malformed host replies fail closed.
        #[derive(Deserialize)]
        #[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
        enum Wire {
            Pending {
                #[serde(rename = "occurrenceId")]
                occurrence_id: IdempotencyKey,
            },
            Received {
                #[serde(rename = "occurrenceId")]
                occurrence_id: IdempotencyKey,
                #[serde(rename = "runId")]
                run_id: RunId,
                #[serde(rename = "requestId")]
                request_id: VectorId,
            },
            Timeout {
                #[serde(rename = "occurrenceId")]
                occurrence_id: IdempotencyKey,
            },
        }
        let (occurrence_id, outcome) = match Wire::deserialize(deserializer)? {
            Wire::Pending { occurrence_id } => (occurrence_id, InboxWaitOutcome::Pending),
            Wire::Received {
                occurrence_id,
                run_id,
                request_id,
            } => (
                occurrence_id,
                InboxWaitOutcome::Received { run_id, request_id },
            ),
            Wire::Timeout { occurrence_id } => (occurrence_id, InboxWaitOutcome::Timeout),
        };
        Ok(Self {
            occurrence_id,
            outcome,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "status", rename_all = "snake_case")]
pub enum InboxWaitOutcome {
    Pending,
    Received {
        #[serde(rename = "runId")]
        run_id: RunId,
        #[serde(rename = "requestId")]
        request_id: VectorId,
    },
    Timeout,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InboxWaitSyncError {
    #[error("host does not support request inbox waits")]
    Unsupported,
    #[error("inbox frontier is stale")]
    Stale,
    #[error("inbox writer is obsolete")]
    ObsoleteWriter,
    #[error("inbox_authority_revoked")]
    AuthorityRevoked,
    #[error("inbox synchronization unavailable")]
    Unavailable,
    #[error("invalid inbox synchronization response")]
    InvalidResponse,
}

/// Canonical ordering makes identical cuts byte stable across replay and controller recovery.
pub(crate) fn active_holds(snapshot: &crate::v2_run_ledger::RunSnapshot) -> Vec<InboxWaitHold> {
    use openengine_cluster_protocol::RunSuspension;
    use crate::v2_run_ledger::RunPhase;
    if !matches!(snapshot.phase, RunPhase::Running | RunPhase::Suspended)
        || snapshot.force_stop_requested
        || snapshot.primary_graph.is_some()
        || snapshot.inbox_retired
    {
        return Vec::new();
    }
    let mut holds: Vec<_> = snapshot
        .branches
        .values()
        .filter_map(|branch| {
            let RunSuspension::Inbox {
                created_at, inbox, ..
            } = branch.suspension.as_ref()?
            else {
                return None;
            };
            Some(InboxWaitHold {
                occurrence_id: inbox.occurrence_id.clone(),
                from_run_id: inbox.from_run_id.clone(),
                entered_at: *created_at,
                warm_until: inbox.warm_until,
                due_at: inbox.due_at,
            })
        })
        .collect();
    holds.sort_by(|a, b| a.occurrence_id.cmp(&b.occurrence_id));
    holds
}

#[cfg(test)]
pub(crate) mod tests;
