//! Typed payload, state, binding, and basic graph-node constructors for built-in templates.

use std::collections::BTreeMap;

use openengine_cluster_protocol::{
    ChoiceBranch, ChoiceNode, DataSelector, FailNode, FailReason, FieldName, FieldPath, GraphNode,
    GraphProfile, GraphSpec, InputBinding, NodeOutputChannel, NodeOutputSelector, PayloadType,
    PolicyBinding, PolicyDefault, PolicyRef, RecordField, SeqNode, SucceedNode, WriteBinding,
};

use crate::native_v2_comment_delivery::review_scope_schema;
use crate::native_v2_delivery::contract::{delivery_result_schema, delivery_signal_labels};
use crate::native_v2_delivery::DeliveryMode;

use super::{
    delivery_mode, enum_label, field_name, field_path, node_name, non_empty, static_value,
    BuiltinTemplateError, TemplateDelivery, ACCEPTANCE_FEEDBACK_FIELD, CODE_FEEDBACK_FIELD,
    DELIVERY_FEEDBACK_FIELD, DESCRIPTION_FIELD, DIAGNOSTIC_MESSAGE_FIELD, ISSUE_NUMBER_FIELD,
    TASK_FIELD, TITLE_FIELD, PHASE_FIELD, CONTINUE_ITEMS_FIELD, REVIEW_CONTEXT_FIELD,
    verdict_labels,
};

pub(super) fn graph(
    initial_input: PayloadType,
    root: GraphNode,
) -> Result<GraphSpec, BuiltinTemplateError> {
    Ok(GraphSpec {
        networks: BTreeMap::new(),
        profile: GraphProfile::Full,
        initial_input,
        policy: PolicyBinding {
            policy: static_value(PolicyRef::new("policy.native-v2@1"))?,
            default: PolicyDefault::Deny,
        },
        root,
    })
}

pub(super) fn sequence(
    name: &str,
    state: PayloadType,
    children: Vec<GraphNode>,
    promoted_state_paths: Vec<FieldPath>,
) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Seq(SeqNode {
        name: node_name(name)?,
        state,
        children: non_empty(children)?,
        promoted_state_paths,
    }))
}

pub(super) fn choice(
    name: &str,
    state: PayloadType,
    branches: Vec<ChoiceBranch>,
    otherwise: Option<GraphNode>,
) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Choice(ChoiceNode {
        name: node_name(name)?,
        state,
        branches: non_empty(branches)?,
        otherwise: otherwise.map(Box::new),
        promoted_state_paths: Vec::new(),
    }))
}

pub(super) fn succeed_null(name: &str) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Succeed(SucceedNode {
        artifacts: Default::default(),
        name: node_name(name)?,
        output: PayloadType::Null,
        bindings: Vec::new(),
    }))
}

pub(super) fn fail(name: &str, reason: &str) -> Result<GraphNode, BuiltinTemplateError> {
    let reason = static_value(FailReason::new(enum_label(reason)?))?;
    Ok(GraphNode::Fail(FailNode {
        name: node_name(name)?,
        reason,
    }))
}

pub(super) fn task_type() -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![(TASK_FIELD, PayloadType::String, true)])
}

pub(super) fn diagnostic_type() -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![(DIAGNOSTIC_MESSAGE_FIELD, PayloadType::String, true)])
}

/// The bounded review diagnostic: an overall message plus optional per-criterion verdicts.
pub(super) fn review_diagnostic_type() -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![
        (DIAGNOSTIC_MESSAGE_FIELD, PayloadType::String, true),
        (
            "criteria",
            array(record_type(vec![
                ("id", PayloadType::String, true),
                ("pass", PayloadType::Boolean, true),
                ("reason", PayloadType::String, true),
            ])?),
            false,
        ),
    ])
}

pub(super) fn software_worker_input_type(
    delivery: TemplateDelivery,
) -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![
        (PHASE_FIELD, phase_type(delivery)?, true),
        (TASK_FIELD, PayloadType::String, true),
        (ACCEPTANCE_FEEDBACK_FIELD, PayloadType::String, true),
        (CODE_FEEDBACK_FIELD, PayloadType::String, true),
        (DELIVERY_FEEDBACK_FIELD, PayloadType::String, true),
    ])
}

pub(super) fn software_input_type(
    delivery: TemplateDelivery,
) -> Result<PayloadType, BuiltinTemplateError> {
    let mut fields = vec![(TASK_FIELD, PayloadType::String, true)];
    if delivery_mode(delivery).is_some() {
        fields.push((ISSUE_NUMBER_FIELD, PayloadType::String, false));
    }
    // Review provenance supplied by `--task-from` or a host. Plain tasks omit it: the reviewer then
    // reports the head it can verify from its own workspace, and the receipt says so instead of
    // inventing a revision.
    fields.push(("reviewScope", static_value(review_scope_schema())?, false));
    record_type(fields)
}

pub(super) fn change_manifest_type() -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![
        (TITLE_FIELD, PayloadType::String, true),
        (DESCRIPTION_FIELD, PayloadType::String, true),
    ])
}

pub(super) fn delivery_input_type() -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![
        (TITLE_FIELD, PayloadType::String, true),
        (DESCRIPTION_FIELD, PayloadType::String, true),
        (ISSUE_NUMBER_FIELD, PayloadType::String, false),
        ("reviewResponses", review_responses_type()?, false),
    ])
}

pub(super) fn review_responses_type() -> Result<PayloadType, BuiltinTemplateError> {
    static_value(crate::native_v2_delivery::contract::review_responses_schema())
}

pub(super) fn software_worker_output_type() -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![
        ("reviewResponses", review_responses_type()?, true),
        (REVIEW_CONTEXT_FIELD, PayloadType::String, true),
    ])
}

pub(super) fn review_input_type() -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![
        (REVIEW_CONTEXT_FIELD, PayloadType::String, true),
        ("reviewResponses", review_responses_type()?, true),
        (TASK_FIELD, PayloadType::String, true),
        (DELIVERY_FEEDBACK_FIELD, PayloadType::String, true),
        // Host-owned provenance, so a truncation receipt can name the reviewed head instead of
        // trusting a free-text feedback string. Absent for a plain task, where the receipt reports
        // the head as unavailable rather than guessing one.
        ("reviewScope", static_value(review_scope_schema())?, false),
    ])
}

fn phase_type(delivery: TemplateDelivery) -> Result<PayloadType, BuiltinTemplateError> {
    let mut labels = verdict_labels()?.values().to_vec();
    if let Some(mode) = delivery_mode(delivery) {
        labels.extend(
            static_value(delivery_signal_labels(mode))?
                .values()
                .iter()
                .cloned(),
        );
    }
    // The required record starts as {} without changing caller-owned initial input.
    record_type(vec![(
        "after",
        PayloadType::Enum {
            values: static_value(super::NonEmptyEnumSet::new(labels))?,
        },
        false,
    )])
}

pub(super) fn software_state(
    delivery: TemplateDelivery,
) -> Result<PayloadType, BuiltinTemplateError> {
    let mut fields = BTreeMap::from([
        (
            field_name(REVIEW_CONTEXT_FIELD)?,
            required(PayloadType::String),
        ),
        (
            field_name("reviewResponses")?,
            required(review_responses_type()?),
        ),
        (field_name(TASK_FIELD)?, required(PayloadType::String)),
        (field_name(PHASE_FIELD)?, required(phase_type(delivery)?)),
        (
            field_name(CONTINUE_ITEMS_FIELD)?,
            required(PayloadType::Array {
                items: Box::new(PayloadType::Null),
            }),
        ),
        (
            field_name(ACCEPTANCE_FEEDBACK_FIELD)?,
            required(PayloadType::String),
        ),
        (
            field_name(CODE_FEEDBACK_FIELD)?,
            required(PayloadType::String),
        ),
        (
            field_name(DELIVERY_FEEDBACK_FIELD)?,
            required(PayloadType::String),
        ),
        // Required so every reviewer reads a defined value. A plain task gets the deterministic
        // empty record, whose trimmed fields leave `head_revision` unknown.
        (
            field_name("reviewScope")?,
            required(static_value(review_scope_schema())?),
        ),
    ]);
    if let Some(mode) = delivery_mode(delivery) {
        add_delivery_state_fields(&mut fields, mode)?;
    }
    Ok(PayloadType::Record { fields })
}

pub(super) fn add_delivery_state_fields(
    fields: &mut BTreeMap<FieldName, RecordField>,
    mode: DeliveryMode,
) -> Result<(), BuiltinTemplateError> {
    fields.insert(
        field_name("reviewResponses")?,
        required(review_responses_type()?),
    );
    fields.insert(field_name(TITLE_FIELD)?, required(PayloadType::String));
    fields.insert(
        field_name(DESCRIPTION_FIELD)?,
        required(PayloadType::String),
    );
    fields.insert(
        field_name(ISSUE_NUMBER_FIELD)?,
        required(PayloadType::String),
    );
    let output = static_value(delivery_result_schema(mode))?;
    for (name, field) in record_fields(output)? {
        fields.insert(name, optional(field.value_type));
    }
    Ok(())
}

pub(super) fn record_type(
    fields: Vec<(&str, PayloadType, bool)>,
) -> Result<PayloadType, BuiltinTemplateError> {
    let fields = fields
        .into_iter()
        .map(|(name, value_type, required)| {
            Ok((
                field_name(name)?,
                RecordField {
                    value_type,
                    required,
                },
            ))
        })
        .collect::<Result<BTreeMap<_, _>, BuiltinTemplateError>>()?;
    Ok(PayloadType::Record { fields })
}

pub(super) fn array(items: PayloadType) -> PayloadType {
    PayloadType::Array {
        items: Box::new(items),
    }
}

pub(super) fn record_fields(
    payload: PayloadType,
) -> Result<BTreeMap<FieldName, RecordField>, BuiltinTemplateError> {
    match payload {
        PayloadType::Record { fields } => Ok(fields),
        _ => Err(BuiltinTemplateError::InvalidStaticContract),
    }
}

pub(super) fn output_fields(payload: &PayloadType) -> Result<Vec<String>, BuiltinTemplateError> {
    match payload {
        PayloadType::Record { fields } => {
            Ok(fields.keys().map(|name| name.as_str().to_owned()).collect())
        }
        _ => Err(BuiltinTemplateError::InvalidStaticContract),
    }
}

pub(super) fn required(value_type: PayloadType) -> RecordField {
    RecordField {
        value_type,
        required: true,
    }
}

pub(super) fn optional(value_type: PayloadType) -> RecordField {
    RecordField {
        value_type,
        required: false,
    }
}

pub(super) fn state_input(
    target: &str,
    source: &str,
) -> Result<InputBinding, BuiltinTemplateError> {
    Ok(InputBinding {
        target: field_path(target)?,
        value: DataSelector::State {
            path: field_path(source)?,
        },
    })
}

pub(super) fn diagnostic_write(
    node: &str,
    target: &str,
) -> Result<WriteBinding, BuiltinTemplateError> {
    write_binding(
        node,
        NodeOutputChannel::Diagnostic,
        DIAGNOSTIC_MESSAGE_FIELD,
        target,
    )
}

pub(super) fn output_write(
    node: &str,
    source: &str,
    target: &str,
) -> Result<WriteBinding, BuiltinTemplateError> {
    write_binding(node, NodeOutputChannel::Out, source, target)
}

pub(super) fn signal_write(
    node: &str,
    source: &str,
    target: &str,
) -> Result<WriteBinding, BuiltinTemplateError> {
    write_binding(node, NodeOutputChannel::Signal, source, target)
}

fn write_binding(
    node: &str,
    channel: NodeOutputChannel,
    source: &str,
    target: &str,
) -> Result<WriteBinding, BuiltinTemplateError> {
    Ok(WriteBinding {
        value: NodeOutputSelector {
            node: node_name(node)?,
            channel,
            path: field_path(source)?,
        },
        target: field_path(target)?,
    })
}
