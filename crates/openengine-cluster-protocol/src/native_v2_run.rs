//! Public native-v2 run admission and inventory values.
//!
//! The protocol carries the immutable resolved source, graph, actual initial value, runtime plan,
//! run title, and existing submission-key seam. Runtime plans declare connection keys and their
//! required environment shape only; resolved values and provider credentials remain private host
//! input.

use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

#[path = "native_v2_run/profile.rs"]
mod profile;
pub use profile::*;
pub const RUN_SUBMIT_METHOD: &str = "run/submit";
pub const RUN_LIST_METHOD: &str = "run/list";
pub const RUN_STATUS_METHOD: &str = "run/status";
pub const RUN_WATCH_METHOD: &str = "run/watch";
pub const RUN_LOGS_METHOD: &str = "run/logs";
pub const RUN_ATTACH_METHOD: &str = "run/attach";
pub const RUN_SUSPEND_METHOD: &str = "run/suspend";
pub const RUN_VECTORS_METHOD: &str = "run/vectors";
pub const RUN_VECTOR_METHOD: &str = "run/vector";
pub const RUN_FORCE_METHOD: &str = "run/force";
pub const RUN_CHECKPOINTS_METHOD: &str = "run/checkpoints";
pub const RUN_RESUME_REQUIREMENTS_METHOD: &str = "run/resume_requirements";
pub const RUN_RESUME_METHOD: &str = "run/resume";
pub const RUN_DISCARD_WORKSPACE_METHOD: &str = "run/discard_workspace";

pub const MAX_DECLARED_ENVIRONMENT_NAMES: usize = 64;
pub const MAX_DECLARED_CONNECTIONS: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeV2RunValueError(pub(crate) &'static str);

impl fmt::Display for NativeV2RunValueError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for NativeV2RunValueError {}

mod decision;
pub use decision::*;

mod environment;
pub use environment::*;
mod active_memory;
pub use active_memory::*;
mod harness_config;
pub use harness_config::*;

mod string_kind_sealed {
    pub trait Sealed {}
}

#[doc(hidden)]
pub trait NativeV2StringKind: string_kind_sealed::Sealed {
    const SCHEMA_NAME: &'static str;

    fn validate(value: &str) -> Result<(), NativeV2RunValueError>;

    fn schema() -> Schema;
}

/// Validated protocol string tagged by its native-v2 value domain.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(try_from = "String")]
pub struct NativeV2String<Kind: NativeV2StringKind>(String, #[serde(skip)] PhantomData<Kind>);

impl<Kind: NativeV2StringKind> NativeV2String<Kind> {
    pub fn new(value: impl Into<String>) -> Result<Self, NativeV2RunValueError> {
        let value = value.into();
        Kind::validate(&value)?;
        Ok(Self(value, PhantomData))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<Kind: NativeV2StringKind> TryFrom<String> for NativeV2String<Kind> {
    type Error = NativeV2RunValueError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<Kind: NativeV2StringKind> Serialize for NativeV2String<Kind> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<Kind: NativeV2StringKind> fmt::Display for NativeV2String<Kind> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<Kind: NativeV2StringKind> JsonSchema for NativeV2String<Kind> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Kind::SCHEMA_NAME.into()
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        Kind::schema()
    }
}

macro_rules! native_v2_string_kind {
    ($kind:ident, $name:ident, $validator:ident, $schema:expr) => {
        #[doc(hidden)]
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum $kind {}

        impl string_kind_sealed::Sealed for $kind {}

        impl NativeV2StringKind for $kind {
            const SCHEMA_NAME: &'static str = stringify!($name);

            fn validate(value: &str) -> Result<(), NativeV2RunValueError> {
                $validator(value)
            }

            fn schema() -> Schema {
                $schema
            }
        }

        pub type $name = NativeV2String<$kind>;
    };
}

fn validate_title(value: &str) -> Result<(), NativeV2RunValueError> {
    validate_non_control_text(
        value,
        256,
        "run title must be 1..=256 non-control characters",
    )
}

fn validate_legacy_repository(value: &str) -> Result<(), NativeV2RunValueError> {
    let Some((owner, name)) = value.split_once('/') else {
        return Err(NativeV2RunValueError(
            "source repository must have the form owner/name",
        ));
    };
    if value.len() > 255
        || name.contains('/')
        || !valid_repository_part(owner)
        || !valid_repository_part(name)
    {
        return Err(NativeV2RunValueError(
            "source repository must have the form owner/name",
        ));
    }
    Ok(())
}

fn validate_repository(value: &str) -> Result<(), NativeV2RunValueError> {
    validate_non_control_bytes(
        value,
        255,
        "source repository ID must be 1..=255 non-control bytes",
    )
}

fn valid_repository_part(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn validate_branch(value: &str) -> Result<(), NativeV2RunValueError> {
    let valid = !value.is_empty()
        && value.len() <= 255
        && !value.starts_with('-')
        && !value.ends_with('.')
        && !value.ends_with('/')
        && !value.ends_with(".lock")
        && !value.contains("..")
        && !value.contains("@{")
        && value.bytes().all(|byte| {
            byte.is_ascii_graphic()
                && !matches!(byte, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        });
    if valid {
        Ok(())
    } else {
        Err(NativeV2RunValueError(
            "source target branch is not a valid bounded Git branch",
        ))
    }
}

fn validate_revision(value: &str) -> Result<(), NativeV2RunValueError> {
    if matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(NativeV2RunValueError(
            "source base revision must be exactly 40 or 64 lowercase hexadecimal characters",
        ))
    }
}

fn validate_model(value: &str) -> Result<(), NativeV2RunValueError> {
    validate_non_control_text(
        value,
        2_048,
        "model ID must be 1..=2048 non-control characters",
    )
}

fn validate_runtime_id(value: &str) -> Result<(), NativeV2RunValueError> {
    validate_non_control_bytes(
        value,
        128,
        "runtime identifier must be 1..=128 non-control bytes",
    )
}

fn validate_run_size(value: &str) -> Result<(), NativeV2RunValueError> {
    validate_non_control_text(
        value,
        128,
        "run size must be 1..=128 non-control characters",
    )
}

fn validate_environment_name(value: &str) -> Result<(), NativeV2RunValueError> {
    let mut bytes = value.bytes();
    let first = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_');
    if value.len() <= 128 && first && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        Ok(())
    } else {
        Err(NativeV2RunValueError(
            "environment variable name must match [A-Za-z_][A-Za-z0-9_]* and be at most 128 bytes",
        ))
    }
}

fn validate_connection_key(value: &str) -> Result<(), NativeV2RunValueError> {
    validate_non_control_bytes(
        value,
        128,
        "connection key must be 1..=128 non-control bytes",
    )
}

fn validate_launch_name(value: &str) -> Result<(), NativeV2RunValueError> {
    validate_non_control_bytes(value, 128, "launch name must be 1..=128 non-control bytes")
}

fn validate_profile_name(value: &str) -> Result<(), NativeV2RunValueError> {
    let mut bytes = value.bytes();
    let valid = value.len() <= 64
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    if valid {
        Ok(())
    } else {
        Err(NativeV2RunValueError(
            "run profile name must match [A-Za-z0-9][A-Za-z0-9._-]{0,63}",
        ))
    }
}

fn validate_non_control_text(
    value: &str,
    maximum: usize,
    message: &'static str,
) -> Result<(), NativeV2RunValueError> {
    if value.is_empty() || value.chars().count() > maximum || value.chars().any(char::is_control) {
        Err(NativeV2RunValueError(message))
    } else {
        Ok(())
    }
}

fn validate_non_control_bytes(
    value: &str,
    maximum: usize,
    message: &'static str,
) -> Result<(), NativeV2RunValueError> {
    if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
        Err(NativeV2RunValueError(message))
    } else {
        Ok(())
    }
}

native_v2_string_kind!(
    RunTitleKind,
    RunTitle,
    validate_title,
    json_schema!({
        "type": "string",
        "minLength": 1,
        "maxLength": 256,
        "pattern": r"^[^\u0000-\u001f\u007f-\u009f]+$"
    })
);
native_v2_string_kind!(
    SourceRepositoryIdKind,
    SourceRepositoryId,
    validate_repository,
    json_schema!({
        "type": "string",
        "minLength": 1,
        "maxLength": 255,
        "pattern": r"^[^\u0000-\u001f\u007f-\u009f]+$"
    })
);
native_v2_string_kind!(
    SourceBranchIdKind,
    SourceBranchId,
    validate_branch,
    json_schema!({ "type": "string", "minLength": 1, "maxLength": 255 })
);
native_v2_string_kind!(
    SourceRevisionIdKind,
    SourceRevisionId,
    validate_revision,
    json_schema!({ "type": "string", "pattern": "^([0-9a-f]{40}|[0-9a-f]{64})$" })
);
native_v2_string_kind!(
    HarnessIdKind,
    HarnessId,
    validate_runtime_id,
    json_schema!({ "type": "string", "minLength": 1, "maxLength": 128,
        "pattern": r"^[^\u0000-\u001f\u007f-\u009f]+$" })
);
native_v2_string_kind!(
    ProviderIdKind,
    ProviderId,
    validate_runtime_id,
    json_schema!({ "type": "string", "minLength": 1, "maxLength": 128,
        "pattern": r"^[^\u0000-\u001f\u007f-\u009f]+$" })
);
native_v2_string_kind!(
    ModelIdKind,
    ModelId,
    validate_model,
    json_schema!({ "type": "string", "minLength": 1, "maxLength": 2048 })
);
native_v2_string_kind!(
    EnvironmentVariableNameKind,
    EnvironmentVariableName,
    validate_environment_name,
    json_schema!({
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^[A-Za-z_][A-Za-z0-9_]*$"
    })
);
native_v2_string_kind!(
    ConnectionKeyKind,
    ConnectionKey,
    validate_connection_key,
    json_schema!({
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": r"^[^\u0000-\u001f\u007f-\u009f]+$"
    })
);
native_v2_string_kind!(
    RunProfileNameKind,
    RunProfileName,
    validate_profile_name,
    json_schema!({
        "type": "string",
        "minLength": 1,
        "maxLength": 64,
        "pattern": "^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$"
    })
);

// Display snapshots, independent of the saved resource's identity or lifetime.
native_v2_string_kind!(
    RunLaunchNameKind,
    RunLaunchName,
    validate_launch_name,
    json_schema!({ "type": "string", "minLength": 1, "maxLength": 128,
        "pattern": r"^[^\u0000-\u001f\u007f-\u009f]+$" })
);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "ResolvedSourceWire", rename_all = "camelCase")]
pub struct ResolvedSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<crate::SourceComparison>,
    pub repository: SourceRepositoryId,
    pub branch: SourceBranchId,
    pub revision: SourceRevisionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<ResolvedGitRemote>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ResolvedSourceWire {
    #[serde(default)]
    comparison: Option<crate::SourceComparison>,
    repository: SourceRepositoryId,
    branch: SourceBranchId,
    revision: SourceRevisionId,
    #[serde(default)]
    remote: Option<ResolvedGitRemote>,
}

impl TryFrom<ResolvedSourceWire> for ResolvedSource {
    type Error = NativeV2RunValueError;

    fn try_from(wire: ResolvedSourceWire) -> Result<Self, Self::Error> {
        if let Some(comparison) = &wire.comparison {
            // Comparison URLs are canonical HTTPS web locators and must never carry authority.
            crate::SourceForgeBaseUrl::new(&comparison.url)?;
        }
        if wire.remote.is_none() {
            validate_legacy_repository(wire.repository.as_str())?;
        }
        Ok(Self {
            comparison: wire.comparison,
            repository: wire.repository,
            branch: wire.branch,
            revision: wire.revision,
            remote: wire.remote,
        })
    }
}

impl JsonSchema for ResolvedSource {
    fn schema_name() -> Cow<'static, str> {
        "ResolvedSource".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let wire = generator.subschema_for::<ResolvedSourceWire>();
        json_schema!({"allOf": [wire, {
            "if": {"required": ["remote"], "properties": {"remote": {"type": "object"}}},
            "else": {"properties": {"repository": {
                "pattern": "^[A-Za-z0-9._-]{1,100}/[A-Za-z0-9._-]{1,100}$"
            }}}
        }]})
    }
}

impl ResolvedSource {
    /// Legacy GitHub source records retain their original wire shape and compatibility.
    #[must_use]
    pub fn requires_git_transport(&self) -> bool {
        self.remote.is_some() || self.revision.as_str().len() == 64
    }
}

mod source;
pub use source::*;
mod file_inputs;
pub use file_inputs::*;

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CopilotProvider {
    Github,
    #[serde(rename = "openai")]
    OpenAi,
    Anthropic,
    #[serde(rename = "openrouter")]
    OpenRouter,
    Gateway,
    Bedrock,
}

native_v2_string_kind!(
    RunSizeKind,
    RunSize,
    validate_run_size,
    json_schema!({ "type": "string", "minLength": 1, "maxLength": 128,
        "pattern": r"^[^\u0000-\u001f\u007f-\u009f]+$" })
);

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CodexProvider {
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "openrouter")]
    OpenRouter,
    Gateway,
    Bedrock,
    Foundry,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeProvider {
    Anthropic,
    #[serde(rename = "openrouter")]
    OpenRouter,
    Gateway,
    Bedrock,
    Foundry,
}

/// Provider lanes owned by the Pi harness.
///
/// Each variant names one Pi provider whose credentials resolve through a named connection. Pi
/// owns the wire behavior of every lane; this enum only selects which lane the adapter
/// configures and which requirements admission materializes.
#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum PiProvider {
    Github,
    Anthropic,
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "openrouter")]
    OpenRouter,
    Gateway,
    Bedrock,
    Google,
}

impl PiProvider {
    /// True when a local run can reuse the user's stored Pi login for this lane, so the lane needs
    /// no connection. Pi resolves credentials from its own agent directory before the process
    /// environment, so native reuse means exactly that stored credential.
    #[must_use]
    pub const fn natively_authenticated(self) -> bool {
        matches!(
            self,
            Self::Anthropic | Self::OpenAi | Self::Github | Self::Google
        )
    }
}

/// One opaque harness/provider pair. Installed adapters own compatibility and execution policy.
#[derive(
    Clone, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(deny_unknown_fields)]
pub struct RuntimeLane {
    pub harness: HarnessId,
    pub provider: ProviderId,
}

impl RuntimeLane {
    pub fn new(
        harness: impl Into<String>,
        provider: impl Into<String>,
    ) -> Result<Self, NativeV2RunValueError> {
        Ok(Self {
            harness: HarnessId::new(harness)?,
            provider: ProviderId::new(provider)?,
        })
    }

    #[must_use]
    pub fn harness_name(&self) -> &str {
        self.harness.as_str()
    }

    #[must_use]
    pub fn provider_name(&self) -> &str {
        self.provider.as_str()
    }
}

macro_rules! native_provider_names {
    ($provider:ty, {$($variant:path => $name:literal),+ $(,)?}) => {
        impl $provider {
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self { $($variant => $name,)+ }
            }
        }

        impl std::str::FromStr for $provider {
            type Err = NativeV2RunValueError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($name => Ok($variant),)+
                    _ => Err(NativeV2RunValueError("provider is unsupported by this harness")),
                }
            }
        }

        impl From<$provider> for ProviderId {
            fn from(value: $provider) -> Self {
                Self(value.name().to_owned(), PhantomData)
            }
        }
    };
}

native_provider_names!(CopilotProvider, {
    CopilotProvider::Github => "github",
    CopilotProvider::OpenAi => "openai",
    CopilotProvider::Anthropic => "anthropic",
    CopilotProvider::OpenRouter => "openrouter",
    CopilotProvider::Gateway => "gateway",
    CopilotProvider::Bedrock => "bedrock",
});
native_provider_names!(CodexProvider, {
    CodexProvider::OpenAi => "openai",
    CodexProvider::OpenRouter => "openrouter",
    CodexProvider::Gateway => "gateway",
    CodexProvider::Bedrock => "bedrock",
    CodexProvider::Foundry => "foundry",
});
native_provider_names!(ClaudeProvider, {
    ClaudeProvider::Anthropic => "anthropic",
    ClaudeProvider::OpenRouter => "openrouter",
    ClaudeProvider::Gateway => "gateway",
    ClaudeProvider::Bedrock => "bedrock",
    ClaudeProvider::Foundry => "foundry",
});
native_provider_names!(PiProvider, {
    PiProvider::Github => "github",
    PiProvider::Anthropic => "anthropic",
    PiProvider::OpenAi => "openai",
    PiProvider::OpenRouter => "openrouter",
    PiProvider::Gateway => "gateway",
    PiProvider::Bedrock => "bedrock",
    PiProvider::Google => "google",
});

impl fmt::Display for RuntimeLane {
    /// Prints `harness/provider` with the wire names, for example `claude/anthropic`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}/{}",
            self.harness_name(),
            self.provider_name()
        )
    }
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Deserialize,
    Eq,
    Hash,
    JsonSchema,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SessionScope {
    #[default]
    Execution,
    NodeInstance,
}

mod mcp;
pub use mcp::{DeclaredMcp, McpTools, McpRequirements};
mod runtime;
pub use runtime::{
    DeclaredConnections, DeclaredEnvironment, MAX_MODEL_CONTEXT_WINDOW, MAX_MODEL_MAX_TOKENS,
    MIN_MODEL_CONTEXT_WINDOW, MIN_MODEL_MAX_TOKENS, NodeRuntimeBinding, PullRequestFeedback,
    ScriptEffect, deserialize_optional_model_limit,
};

mod checkpoints;
pub use checkpoints::*;

mod wire;
pub use wire::{
    RunDiscardWorkspaceParams, RunDiscardWorkspaceResult, RunListParams, RunListResult,
    RunResumeParams, RunResumeResult, RunSubmission, RunSubmitParams, RunSubmitResult, RuntimePlan,
    run_connection_requirements, run_connection_requirements_with_source,
};

#[cfg(test)]
#[path = "native_v2_run/tests.rs"]
mod tests;

mod steering;
pub use steering::*;

mod vectors;
pub use vectors::*;

mod requests;
pub use requests::*;

mod resume_runtime;
pub use resume_runtime::{
    RunResumeRuntime, UniformRuntimePlan, RunResumeRequirementsParams, RunResumeRequirementsResult,
};

mod workspace;
pub use workspace::{
    RunWorkspacesDiscovery, RunWorkspace, WorkspacePlacement, RUN_WORKSPACES_KIND, seed_name,
};

pub(crate) use checkpoints::deserialize_checkpoints;
