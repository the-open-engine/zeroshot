use openengine_cluster_protocol::{IDEMPOTENCY_REUSE, NOT_FOUND, RUN_CONFLICT};
use openengine_cluster_client::ClientError;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::NativeV2CliError;
use crate::native_v2_admission::NativeV2AdmissionError;
use crate::native_v2_delivery::GITHUB_TOKEN_ENV;
use crate::native_v2_supervisor::RunEnvironmentError;

pub const ERROR_FORMAT_ENV: &str = "ZEROSHOT_ERROR_FORMAT";
pub const JSON_ERROR_FORMAT: &str = "json";
const ERROR_SCHEMA: &str = "zeroshot.error/v1";
const CONNECTION_SET_HELP_COMMAND: &str = "zeroshot connection set --help";
/// Printed after a failed run's plain-text error. JSON error output never includes it.
const FAILED_RUN_HELP: &str = "Stuck? Ask in Discord: https://theopenengine.com/discord";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticKind {
    InvalidRequest,
    Protocol,
    HistoryReset,
    RunFailed,
    RunNotFound,
    SubmissionConflict,
    Target,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeV2CliDiagnostic {
    schema: &'static str,
    kind: DiagnosticKind,
    code: String,
    message: String,
    path: Option<Vec<Value>>,
    node: Option<String>,
    details: Value,
}

impl NativeV2CliDiagnostic {
    pub fn target(message: impl Into<String>) -> Self {
        Self::new(DiagnosticKind::Target, "target.unavailable", message)
    }

    fn new(kind: DiagnosticKind, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            schema: ERROR_SCHEMA,
            kind,
            code: code.into(),
            message: message.into(),
            path: None,
            node: None,
            details: json!({}),
        }
    }

    fn with_context(mut self, node: Option<String>, details: Value) -> Self {
        self.node = node;
        self.details = object_details(details);
        self
    }

    fn with_details(self, details: Value) -> Self {
        self.with_context(None, details)
    }
}

impl NativeV2CliError {
    /// A line for people reading the plain-text error, printed after it.
    #[must_use]
    pub fn human_help(&self) -> Option<&'static str> {
        matches!(self, Self::RunFailed(_)).then_some(FAILED_RUN_HELP)
    }

    #[must_use]
    pub fn diagnostic(&self) -> NativeV2CliDiagnostic {
        if matches!(self, Self::HistoryReset) {
            return NativeV2CliDiagnostic::new(
                DiagnosticKind::HistoryReset,
                "history.reset",
                self.to_string(),
            );
        }
        request_diagnostic(self)
            .or_else(|| run_diagnostic(self))
            .or_else(|| protocol_diagnostic(self))
            .unwrap_or_else(|| NativeV2CliDiagnostic::target(self.to_string()))
    }
}

fn request_diagnostic(error: &NativeV2CliError) -> Option<NativeV2CliDiagnostic> {
    let diagnostic = match error {
        NativeV2CliError::Usage(message) => request(usage_code(message), message, None, json!({})),
        NativeV2CliError::Ledger(
            source @ crate::v2_run_ledger::RunLedgerError::AdmittedRunTooLarge {
                submission_bytes,
                input_bytes,
            },
        ) => request(
            "submission.too_large",
            source.to_string(),
            None,
            json!({"submissionBytes":submission_bytes,"inputBytes":input_bytes,"limitBytes":crate::v2_run_ledger::MAX_ADMITTED_RUN_BYTES}),
        ),
        NativeV2CliError::Json { kind, path, source } => request(
            json_code(source),
            error.to_string(),
            None,
            json!({
                "fileKind": kind,
                "filePath": path,
                "line": source.line(),
                "column": source.column(),
            }),
        ),
        NativeV2CliError::Definition(errors) => {
            let first = errors.issues.first();
            let mut diagnostic = request(
                if errors.unknown_field {
                    "json.unknown_field"
                } else {
                    "json.invalid"
                },
                error.to_string(),
                first.and_then(|issue| issue.node.clone()),
                json!({
                    "fileKind": first.map(|issue| issue.file_kind),
                    "filePath": first.map(|issue| &issue.file_path),
                    "line": first.map(|issue| issue.line),
                    "column": first.map(|issue| issue.column),
                    "errors": errors.issues,
                    "truncated": errors.truncated,
                }),
            );
            diagnostic.path = first.map(|issue| issue.path.clone());
            diagnostic
        }
        NativeV2CliError::InitialInput(message) => request(
            "input.type_mismatch",
            error.to_string(),
            None,
            json!({"reason": message}),
        ),
        NativeV2CliError::InvalidRun(source) => request(
            admission_code(source),
            error.to_string(),
            admission_node(source),
            admission_details(source),
        ),
        NativeV2CliError::Environment(name) => request(
            "runtime.missing_environment",
            error.to_string(),
            None,
            json!({"environment": name.as_str()}),
        ),
        NativeV2CliError::RunEnvironment(source) => request(
            environment_code(source),
            error.to_string(),
            None,
            environment_details(source),
        ),
        NativeV2CliError::GitHubToken => request(
            "runtime.invalid_environment",
            error.to_string(),
            None,
            json!({}),
        ),
        NativeV2CliError::Update(_) => request("update.failed", error.to_string(), None, json!({})),
        _ => return None,
    };
    Some(diagnostic)
}

fn request(
    code: &str,
    message: impl Into<String>,
    node: Option<String>,
    details: Value,
) -> NativeV2CliDiagnostic {
    NativeV2CliDiagnostic::new(DiagnosticKind::InvalidRequest, code, message)
        .with_context(node, details)
}

fn usage_code(message: &str) -> &'static str {
    if message.contains("invalid value")
        && (message.contains("--template") || message.contains("<TEMPLATE>"))
    {
        "template.unknown"
    } else if message.contains("template delivery mode")
        || message.contains("not supported by --template")
    {
        "template.unsupported_delivery"
    } else {
        "request.invalid"
    }
}

fn json_code(source: &serde_json::Error) -> &'static str {
    if source.to_string().contains("unknown field") {
        "json.unknown_field"
    } else {
        "json.invalid"
    }
}

fn environment_code(source: &RunEnvironmentError) -> &'static str {
    match source {
        RunEnvironmentError::MissingConnection(_) | RunEnvironmentError::MissingField(_, _) => {
            "runtime.missing_environment"
        }
        _ => "runtime.invalid_environment",
    }
}

fn environment_details(source: &RunEnvironmentError) -> Value {
    match source {
        RunEnvironmentError::MissingConnection(key) => json!({
            "connection": key.as_str(),
            "helpCommand": CONNECTION_SET_HELP_COMMAND,
        }),
        RunEnvironmentError::MissingField(key, field) => json!({
            "connection": key.as_str(),
            "requiredFields": [field.as_str()],
            "helpCommand": CONNECTION_SET_HELP_COMMAND,
        }),
        _ => json!({}),
    }
}

fn admission_code(source: &NativeV2AdmissionError) -> &'static str {
    match source {
        NativeV2AdmissionError::InitialInput(_) => "input.type_mismatch",
        NativeV2AdmissionError::InvalidLoopLimit { .. } => "input.invalid_loop_limit",
        NativeV2AdmissionError::MissingRuntimeBinding { .. } => "runtime.missing_binding",
        NativeV2AdmissionError::UnexpectedRuntimeBinding { .. } => "runtime.unexpected_binding",
        NativeV2AdmissionError::InvalidRuntimeBinding { .. } => "runtime.invalid_binding",
        NativeV2AdmissionError::StackAgentGitHubToken { .. } => "runtime.invalid_environment",
        NativeV2AdmissionError::UnsupportedGraphProfile => "graph.unsupported_profile",
        _ => "request.invalid",
    }
}

fn admission_node(source: &NativeV2AdmissionError) -> Option<String> {
    match source {
        NativeV2AdmissionError::Attempts { node, .. }
        | NativeV2AdmissionError::MissingRuntimeBinding { node }
        | NativeV2AdmissionError::UnexpectedRuntimeBinding { node }
        | NativeV2AdmissionError::MissingAgentInstructions { node }
        | NativeV2AdmissionError::DeliveryInstructionsForbidden { node }
        | NativeV2AdmissionError::DeliveryMustBeVerifier { node }
        | NativeV2AdmissionError::UnsupportedDeliveryWorker { node, .. }
        | NativeV2AdmissionError::DeliveryWorkerRequiresBinding { node, .. }
        | NativeV2AdmissionError::InvalidDeliveryContract { node, .. }
        | NativeV2AdmissionError::StackAgentGitHubToken { node } => Some(node.to_string()),
        _ => None,
    }
}

fn admission_details(source: &NativeV2AdmissionError) -> Value {
    match source {
        NativeV2AdmissionError::DeliveryNodeCount { found, .. } => json!({"found": found}),
        NativeV2AdmissionError::DeclaredEnvironmentTooLarge { found } => json!({"found": found}),
        NativeV2AdmissionError::StackAgentGitHubToken { .. } => {
            json!({"environment": GITHUB_TOKEN_ENV})
        }
        _ => json!({}),
    }
}

fn run_diagnostic(error: &NativeV2CliError) -> Option<NativeV2CliDiagnostic> {
    match error {
        NativeV2CliError::History(error) => {
            use crate::native_v2_observability::history::HistoryProblemCode;
            let kind = match error.code {
                HistoryProblemCode::RunNotFound => DiagnosticKind::RunNotFound,
                HistoryProblemCode::InvalidCursor => DiagnosticKind::InvalidRequest,
                _ => DiagnosticKind::Target,
            };
            Some(
                NativeV2CliDiagnostic::new(kind, error.code.as_str(), &error.message)
                    .with_details(json!({"status": error.status})),
            )
        }
        NativeV2CliError::RunFailed(failure) => Some(
            NativeV2CliDiagnostic::new(DiagnosticKind::RunFailed, "run.failed", error.to_string())
                .with_details(json!({"runId": failure.run_id().as_str()})),
        ),
        NativeV2CliError::RunNotFound { run_id } => Some(
            NativeV2CliDiagnostic::new(
                DiagnosticKind::RunNotFound,
                "run.not_found",
                error.to_string(),
            )
            .with_details(json!({"runId": run_id})),
        ),
        NativeV2CliError::SubmissionConflict { existing_run_id } => Some(
            NativeV2CliDiagnostic::new(
                DiagnosticKind::SubmissionConflict,
                "submission.conflict",
                error.to_string(),
            )
            .with_details(json!({"existingRunId": existing_run_id})),
        ),
        NativeV2CliError::Remote {
            code,
            message,
            details,
        } => Some(remote_diagnostic(code, message, details.clone())),
        _ => None,
    }
}

fn remote_diagnostic(code: &str, message: &str, details: Option<Value>) -> NativeV2CliDiagnostic {
    let mut details = object_details(details.unwrap_or_else(|| json!({})));
    if code.eq_ignore_ascii_case("connection_unavailable") {
        if let Value::Object(details) = &mut details {
            details
                .entry("helpCommand".to_owned())
                .or_insert_with(|| json!(CONNECTION_SET_HELP_COMMAND));
        }
    }
    match code {
        "submission.too_large" => request(code, message, None, details),
        NOT_FOUND => {
            NativeV2CliDiagnostic::new(DiagnosticKind::RunNotFound, "run.not_found", message)
                .with_details(details)
        }
        RUN_CONFLICT | IDEMPOTENCY_REUSE => NativeV2CliDiagnostic::new(
            DiagnosticKind::SubmissionConflict,
            "submission.conflict",
            message,
        )
        .with_details(details),
        _ => NativeV2CliDiagnostic::new(DiagnosticKind::Target, code.to_lowercase(), message)
            .with_details(details),
    }
}

fn protocol_diagnostic(error: &NativeV2CliError) -> Option<NativeV2CliDiagnostic> {
    match error {
        NativeV2CliError::TargetTransport { name, origin, .. } => Some(
            NativeV2CliDiagnostic::target(error.to_string())
                .with_details(json!({"target": name, "origin": origin})),
        ),
        NativeV2CliError::SubmissionOutcomeUnknown {
            name,
            origin,
            submission_key,
            ..
        } => Some(
            NativeV2CliDiagnostic::new(
                DiagnosticKind::Target,
                "submission.outcome_unknown",
                error.to_string(),
            )
            .with_details(json!({
                "target": name,
                "origin": origin,
                "submissionKey": submission_key,
            })),
        ),
        NativeV2CliError::Protocol(_) | NativeV2CliError::OutputJson(_) => {
            Some(NativeV2CliDiagnostic::new(
                DiagnosticKind::Protocol,
                "protocol.invalid",
                error.to_string(),
            ))
        }
        _ => None,
    }
}

fn object_details(details: Value) -> Value {
    match details {
        Value::Object(_) => details,
        value => Value::Object(Map::from_iter([("nativeDetails".to_owned(), value)])),
    }
}

pub(super) fn client_error(error: ClientError) -> NativeV2CliError {
    match error {
        ClientError::Backend(error) => NativeV2CliError::Remote {
            code: error.code,
            message: error.message,
            details: error.details,
        },
        ClientError::Rpc(error) => match error.data {
            Some(data) => NativeV2CliError::Remote {
                code: data.code,
                message: error.message,
                details: data.details,
            },
            None => NativeV2CliError::Protocol(error.message),
        },
        ClientError::Transport(_) => NativeV2CliError::Disconnected,
        error => NativeV2CliError::Protocol(error.to_string()),
    }
}

#[cfg(test)]
#[path = "diagnostic/tests.rs"]
mod tests;
