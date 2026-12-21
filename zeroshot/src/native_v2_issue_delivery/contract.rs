//! Forge-neutral authored contract. Destination classification is owned by the adapter.
use std::collections::BTreeMap;
use openengine_cluster_protocol::{ContractValueError, FieldName, PayloadType, RecordField};
use serde::Deserialize;

pub const ISSUE_DELIVERY_WORKER_REF: &str = "builtin.issue-delivery.write@1";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct IssueEntry {
    pub url: String,
    pub title: Option<String>,
    pub body: Option<String>,
    pub labels: Option<Vec<String>>,
    pub remove_labels: Option<Vec<String>>,
    pub comments: Option<Vec<String>>,
    pub close: Option<bool>,
}

fn record(fields: &[(&str, PayloadType, bool)]) -> Result<PayloadType, ContractValueError> {
    Ok(PayloadType::Record {
        fields: fields
            .iter()
            .map(|(name, ty, required)| {
                Ok((
                    FieldName::new(*name)?,
                    RecordField {
                        value_type: ty.clone(),
                        required: *required,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>, ContractValueError>>()?,
    })
}
fn strings() -> PayloadType {
    PayloadType::Array {
        items: Box::new(PayloadType::String),
    }
}
pub fn issue_input_schema() -> Result<PayloadType, ContractValueError> {
    let entry = record(&[
        ("url", PayloadType::String, true),
        ("title", PayloadType::String, false),
        ("body", PayloadType::String, false),
        ("labels", strings(), false),
        ("removeLabels", strings(), false),
        ("comments", strings(), false),
        ("close", PayloadType::Boolean, false),
    ])?;
    record(&[(
        "issues",
        PayloadType::Array {
            items: Box::new(entry),
        },
        true,
    )])
}
pub fn issue_result_schema() -> Result<PayloadType, ContractValueError> {
    record(&[(
        "issues",
        PayloadType::Array {
            items: Box::new(record(&[("url", PayloadType::String, true)])?),
        },
        true,
    )])
}
