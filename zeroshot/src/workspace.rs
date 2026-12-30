//! Native authoring services shared by standalone and hosted browser workspaces.
//! These operations only produce drafts or validate them; they never store profiles or run graphs.

use openengine_cluster_protocol::{GraphDiagnostic, GraphSpec, RuntimePlan};
use openengine_cluster_server::admission::VerificationError;
use serde_json::{json, Value};

use crate::native_v2_admission::{DeliveryPolicy, NativeV2Admission, NativeV2AdmissionError};
use crate::native_v2_cli::{BuiltinGraphTemplate, TemplateDelivery};

#[path = "profile_ui/catalog.rs"]
mod catalog;
#[path = "profile_ui/data.rs"]
mod data;
pub use data::data_needs_profile_results;
#[path = "profile_ui/profile_results.rs"]
mod profile_results;
pub use profile_results::{data_with_resolved_profiles, profile_outputs};
#[path = "profile_ui/outcomes.rs"]
mod outcomes;
#[path = "profile_ui/setup.rs"]
mod setup;
#[path = "profile_ui/template_runtime.rs"]
mod template_runtime;

/// A native workspace problem, independent of an HTTP framework or profile store.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct WorkspaceError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl WorkspaceError {
    fn invalid(message: String) -> Self {
        Self {
            status: 422,
            code: "invalid_profile",
            message,
        }
    }
    fn internal(message: String) -> Self {
        Self {
            status: 500,
            code: "profile_store_error",
            message,
        }
    }
}

/// Native templates, worker contracts and runtime schema. The host adds workspace identity.
pub fn catalog() -> Result<Value, WorkspaceError> {
    catalog_with_harnesses(&crate::harnesses::HarnessRegistry::core())
}

/// Supplies authoring metadata for the host's explicitly selected implementations.
pub fn catalog_with_harnesses(
    harnesses: &crate::harnesses::HarnessRegistry,
) -> Result<Value, WorkspaceError> {
    catalog_with_checkpoint_policy(harnesses, false)
}

/// Preserve template checkpoint opt-out only for a host that supports it. Hosted consumers must
/// use the same explicit policy as admission and discovery; legacy catalogs keep checkpoints on.
pub fn catalog_with_checkpoint_policy(
    harnesses: &crate::harnesses::HarnessRegistry,
    workspace_checkpoint_opt_out: bool,
) -> Result<Value, WorkspaceError> {
    Ok(json!({
        "version": 1,
        "templates": catalog::templates(workspace_checkpoint_opt_out)?,
        "workers": catalog::workers()?,
        "runtimeSchema": schemars::schema_for!(RuntimePlan),
        "harnesses": harnesses.descriptors().collect::<Vec<_>>(),
        "setupLanes": setup::lanes(harnesses)?,
    }))
}

/// Derive hosted access from an authored runtime without reading secrets or saving a profile.
/// The returned runtime preserves custom declarations and applies native contained-provider defaults.
pub fn profile_setup(request: Value) -> Result<Value, WorkspaceError> {
    profile_setup_with_harnesses(request, &crate::harnesses::HarnessRegistry::core())
}

/// Prepare connection access using the same registry advertised and admitted by this host.
pub fn profile_setup_with_harnesses(
    request: Value,
    harnesses: &crate::harnesses::HarnessRegistry,
) -> Result<Value, WorkspaceError> {
    setup::apply(request, harnesses)
}

/// Apply a graph outcome operation to a draft without persisting or admitting it.
pub fn author(request: Value) -> Result<Value, WorkspaceError> {
    let request = serde_json::from_value(request).map_err(decode_error)?;
    serde_json::to_value(outcomes::apply(request)?)
        .map_err(|error| WorkspaceError::internal(error.to_string()))
}

/// Apply an input/output operation using the native graph's data-flow rules.
pub fn data(request: Value) -> Result<Value, WorkspaceError> {
    let request = serde_json::from_value(request).map_err(decode_error)?;
    serde_json::to_value(data::apply(request)?)
        .map_err(|error| WorkspaceError::internal(error.to_string()))
}

/// Validate a stored profile using the same admission policy as the standalone editor.
pub async fn validate_profile(
    graph: &GraphSpec,
    runtime: &RuntimePlan,
) -> Result<(), WorkspaceError> {
    validate_profile_with_harnesses(graph, runtime, &crate::harnesses::HarnessRegistry::core())
        .await
}

/// Applies the same graph checks with an explicit local or custom host registry.
pub async fn validate_profile_with_harnesses(
    graph: &GraphSpec,
    runtime: &RuntimePlan,
    harnesses: &crate::harnesses::HarnessRegistry,
) -> Result<(), WorkspaceError> {
    check_profile_with_harnesses(graph, runtime, harnesses)
        .await
        .map_err(|rejection| rejection.error)
}

/// A profile the native checks refuse. The message names the first problem only; `diagnostics`
/// holds every problem the graph check found, each with the path to its node.
#[derive(Debug, thiserror::Error)]
#[error("{error}")]
pub struct ProfileRejection {
    pub error: WorkspaceError,
    pub diagnostics: Vec<GraphDiagnostic>,
}

/// [`validate_profile_with_harnesses`] for a host that shows each problem at its node.
pub async fn check_profile_with_harnesses(
    graph: &GraphSpec,
    runtime: &RuntimePlan,
    harnesses: &crate::harnesses::HarnessRegistry,
) -> Result<(), ProfileRejection> {
    let mut context = crate::native_v2_admission::NativeV2AdmissionContext::new(
        harnesses,
        DeliveryPolicy::Optional,
    );
    // Profiles are reusable definitions; execution admission checks the actual host capability.
    context.request_inbox = true;
    NativeV2Admission
        .validate_profile_with_context(graph, runtime, context)
        .await
        .map_err(|error| ProfileRejection {
            error: WorkspaceError::invalid(error.to_string()),
            diagnostics: match error {
                NativeV2AdmissionError::GraphVerification(VerificationError::Rejected {
                    diagnostics,
                }) => diagnostics,
                _ => Vec::new(),
            },
        })
}

fn decode_error(error: serde_json::Error) -> WorkspaceError {
    WorkspaceError::invalid(format!("Invalid profile JSON: {error}"))
}
