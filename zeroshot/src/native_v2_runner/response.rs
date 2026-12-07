use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use openengine_cluster_protocol::{
    EnumLabel, FieldName, NonEmptyEnumSet, PayloadType, TokenCount, WorkerOutcome,
};
use serde::Serialize;
use serde_json::Value;

use super::{DriverControl, LiveOutput, LiveOutputStream, NodeRunnerError};

#[path = "response/guidance.rs"]
mod guidance;
#[path = "response/prompt.rs"]
mod prompt;
#[path = "response/review.rs"]
pub(crate) mod review;

pub use prompt::render_agent_prompt;
pub(crate) use prompt::*;

const MAX_RESPONSE_ERROR_BYTES: usize = 8 * 1024;
const MAX_OUTPUT_CORRECTIONS: usize = 2;
const OPENAI_OPTIONAL_NULL_OMISSION: &str = "__zeroshot_omitted_optional_null__";
/// Ephemeral response contract derived from the admitted graph leaf.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodeResponseContract {
    Worker {
        output: PayloadType,
    },
    Verifier {
        output: PayloadType,
        signals: BTreeMap<FieldName, NonEmptyEnumSet>,
        diagnostic: PayloadType,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProviderSchemaDialect {
    Standard,
    OpenAiStrict,
}

/// Native final-answer delivery, selected by the adapter rather than the model or provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResponseDelivery {
    Message,
    StructuredOutput,
}

impl ResponseDelivery {
    fn instruction(self) -> &'static str {
        match self {
            Self::Message => "Return only JSON with no Markdown or commentary. ",
            Self::StructuredOutput => {
                "Submit the final answer exactly once using the session-provided StructuredOutput \
                 tool. Do not also write the final answer as a text message. "
            }
        }
    }
}

/// Filesystem authority supplied by the host, never inferred from an authored string.
#[derive(Clone, Copy)]
pub(crate) struct FilepathContext<'a> {
    pub(crate) workspace: &'a Path,
    pub(crate) inputs: &'a [std::path::PathBuf],
}
impl<'a> From<&'a Path> for FilepathContext<'a> {
    fn from(workspace: &'a Path) -> Self {
        Self {
            workspace,
            inputs: &[],
        }
    }
}
impl FilepathContext<'_> {
    fn resolve(self, path: &str) -> std::io::Result<std::path::PathBuf> {
        crate::native_v2_files::filepath_source(self.workspace, self.inputs, path)
    }
}

impl NodeResponseContract {
    pub(crate) fn provider_schema(&self, dialect: ProviderSchemaDialect) -> Value {
        closed_object_schema(
            BTreeMap::from([("response".to_owned(), self.response_schema(dialect))]),
            vec!["response".to_owned()],
        )
    }

    fn response_schema(&self, dialect: ProviderSchemaDialect) -> Value {
        match self {
            Self::Worker { output } => payload_schema(output, dialect),
            Self::Verifier {
                output,
                signals,
                diagnostic,
            } => {
                let bounded_review = review::payload_has_criteria(diagnostic);
                let signal_properties = signals
                    .iter()
                    .filter(|(name, _)| !is_optional_signal(name, bounded_review))
                    .map(|(name, labels)| {
                        (
                            name.as_str().to_owned(),
                            enum_schema(labels.values().iter().map(EnumLabel::as_str)),
                        )
                    })
                    .collect::<BTreeMap<_, _>>();
                let mut diagnostic_schema = payload_schema(diagnostic, dialect);
                if bounded_review {
                    review::annotate_schema(
                        &mut diagnostic_schema,
                        dialect == ProviderSchemaDialect::Standard,
                    );
                }
                let mut schema = closed_object_schema(
                    BTreeMap::from([
                        ("diagnostic".to_owned(), diagnostic_schema),
                        ("output".to_owned(), payload_schema(output, dialect)),
                        (
                            "signals".to_owned(),
                            closed_object_schema(
                                signal_properties,
                                signals
                                    .keys()
                                    .filter(|name| !is_optional_signal(name, bounded_review))
                                    .map(|name| name.as_str().to_owned())
                                    .collect(),
                            ),
                        ),
                    ]),
                    vec![
                        "diagnostic".to_owned(),
                        "output".to_owned(),
                        "signals".to_owned(),
                    ],
                );
                if bounded_review {
                    if let Some(object) = schema.as_object_mut() {
                        object.insert(
                            "description".to_owned(),
                            Value::String(review::schema_description()),
                        );
                    }
                }
                schema
            }
        }
    }

    /// True only for the compact per-criterion verdict contract.
    ///
    /// A specialist review graph also publishes `findings`, as ordinary output, and its complete
    /// finding list is part of its own contract. Keying the shape caps and the `truncated` signal
    /// on that field would silently replace those graphs' contract with this one.
    pub(crate) fn is_bounded_review(&self) -> bool {
        matches!(
            self,
            Self::Verifier { diagnostic, .. } if review::payload_has_criteria(diagnostic)
        )
    }

    /// A valid verifier outcome carrying a `truncated` signal, used when the provider stopped at
    /// its output limit. The signal label names the actual outcome, so the graph's failure reason
    /// and the run receipt agree. The graph routes that signal to its own failure reason, so
    /// truncation is never mistaken for an unreadable verdict or a genuine rejection.
    pub(crate) fn truncated_outcome(&self, message: &str, reason: &str) -> Option<WorkerOutcome> {
        let Self::Verifier {
            output,
            signals,
            diagnostic,
        } = self
        else {
            return None;
        };
        if !signals
            .keys()
            .any(|name| name.as_str() == review::TRUNCATED_FIELD)
        {
            return None;
        }
        let mut actual = BTreeMap::new();
        for (name, labels) in signals {
            let label = if name.as_str() == review::TRUNCATED_FIELD {
                // A saved graph may predate the named outcomes and declare only
                // `["false", "true"]`. Never invent a label its own guards cannot read.
                truncation_label(labels, reason)?
            } else if name.as_str() == review::VERDICT_FIELD
                && labels
                    .values()
                    .iter()
                    .any(|label| label.as_str() == "rejected")
            {
                "rejected"
            } else {
                labels.values().first()?.as_str()
            };
            actual.insert(name.clone(), EnumLabel::new(label).ok()?);
        }
        let mut output = if matches!(output, PayloadType::Null) {
            // A null contract would report the truncation itself as `output: null`.
            Value::Object(serde_json::Map::new())
        } else {
            review::default_payload_value(output)
        };
        if let Value::Object(object) = &mut output {
            for (field, value) in [
                (
                    "title",
                    "Review verdict truncated; the reviewed head is preserved",
                ),
                ("description", message),
            ] {
                if object.contains_key(field) {
                    object.insert(field.to_owned(), Value::String(value.to_owned()));
                }
            }
        }
        let message = if message.starts_with(review::TRUNCATION_OUTCOME_PREFIX) {
            message.to_owned()
        } else {
            format!("{}{message}", review::TRUNCATION_OUTCOME_PREFIX)
        };
        Some(WorkerOutcome::Verifier {
            output,
            signals: actual,
            diagnostic: review::diagnostic_with_message(diagnostic, &message),
            artifacts: Vec::new(),
        })
    }

    /// The effective output budget for a node: exactly the limit the caller declared. Reviewers are
    /// ordinary nodes here; the runtime neither invents a review budget nor refuses a declared one.
    pub(crate) fn effective_max_output_tokens(&self, declared: Option<u32>) -> Option<u32> {
        declared
    }

    #[cfg(test)]
    pub(crate) fn parse_agent_response(
        &self,
        response: &str,
    ) -> Result<WorkerOutcome, NodeResponseError> {
        let value = serde_json::from_str(response).map_err(|error| {
            let message = format!("final response is not valid JSON: {error}");
            if error.is_eof() {
                NodeResponseError::new(message).mark_truncated()
            } else {
                NodeResponseError::new(message)
            }
        })?;
        self.parse_agent_value(value)
    }

    pub(crate) fn parse_agent_value(
        &self,
        value: Value,
    ) -> Result<WorkerOutcome, NodeResponseError> {
        let mut outcome = match self {
            Self::Worker { .. } => WorkerOutcome::Verified {
                output: value,
                artifacts: Vec::new(),
            },
            Self::Verifier { .. } => {
                if !value.is_object() {
                    return Err(NodeResponseError::new(
                        "verifier response must be an object containing exactly output, signals, and diagnostic".to_owned(),
                    ));
                }
                let verifier: VerifierResponse = serde_json::from_value(value).map_err(|error| {
                    NodeResponseError::new(format!(
                        "verifier response must contain exactly output, signals, and diagnostic: {error}"
                    ))
                })?;
                WorkerOutcome::Verifier {
                    output: verifier.output,
                    signals: verifier.signals,
                    diagnostic: verifier.diagnostic,
                    artifacts: Vec::new(),
                }
            }
        };
        self.validate_agent_outcome(&outcome)?;
        if let (
            Self::Verifier {
                diagnostic: expected_diagnostic,
                ..
            },
            WorkerOutcome::Verifier {
                diagnostic: actual_diagnostic,
                ..
            },
        ) = (self, &mut outcome)
            && review::payload_has_findings(expected_diagnostic)
        {
            review::merge_findings_into_message(actual_diagnostic, "diagnostic")
                .map_err(NodeResponseError::new)?;
        }
        Ok(outcome)
    }

    pub(crate) fn validate_filepaths(
        &self,
        outcome: &WorkerOutcome,
        workspace: FilepathContext<'_>,
    ) -> Result<(), NodeResponseError> {
        match (self, outcome) {
            (Self::Worker { output: schema }, WorkerOutcome::Verified { output, .. }) => {
                validate_paths(schema, output, workspace, "$.output")
            }
            (
                Self::Verifier {
                    output: schema,
                    diagnostic: diagnostic_schema,
                    ..
                },
                WorkerOutcome::Verifier {
                    output, diagnostic, ..
                },
            ) => {
                validate_paths(schema, output, workspace, "$.output")?;
                validate_paths(diagnostic_schema, diagnostic, workspace, "$.diagnostic")
            }
            _ => Ok(()),
        }
    }

    fn normalize_openai_response(&self, value: &mut Value) {
        match self {
            Self::Worker { output } => normalize_openai_payload(output, value),
            Self::Verifier {
                output, diagnostic, ..
            } => {
                let Some(response) = value.as_object_mut() else {
                    return;
                };
                if let Some(output_value) = response.get_mut("output") {
                    normalize_openai_payload(output, output_value);
                }
                if let Some(diagnostic_value) = response.get_mut("diagnostic") {
                    normalize_openai_payload(diagnostic, diagnostic_value);
                }
            }
        }
    }

    pub(super) fn validate_outcome(&self, outcome: &WorkerOutcome) -> Result<(), NodeRunnerError> {
        validate_native_v2_outcome(outcome)?;
        if matches!(outcome, WorkerOutcome::Error { .. }) {
            return Ok(());
        }
        if self.is_synthesized_truncation(outcome) {
            return Ok(());
        }
        self.validate_agent_outcome(outcome).map_err(|error| {
            NodeRunnerError::DriverDetail(format!("final output rejected: {error}"))
        })
    }

    /// The runtime owns one synthesized outcome that deliberately substitutes an empty output for
    /// a null-contract reviewer. It is the only outcome exempt from provider-shape revalidation.
    fn is_synthesized_truncation(&self, outcome: &WorkerOutcome) -> bool {
        let (
            Self::Verifier {
                diagnostic: expected,
                signals: declared,
                ..
            },
            WorkerOutcome::Verifier {
                output,
                signals,
                diagnostic,
                ..
            },
        ) = (self, outcome)
        else {
            return false;
        };
        !output.is_null()
            && review::payload_has_criteria(expected)
            && signals.iter().any(|(name, label)| {
                // The label is the contract's own: a saved graph that predates the named
                // outcomes gets its declared truncation label instead of an invented one.
                name.as_str() == review::TRUNCATED_FIELD
                    && label.as_str() != "false"
                    && declared
                        .get(name)
                        .is_some_and(|labels| labels.values().iter().any(|known| known == label))
            })
            && diagnostic
                .get("message")
                .and_then(Value::as_str)
                .is_some_and(|message| message.starts_with(review::TRUNCATION_OUTCOME_PREFIX))
    }

    fn validate_agent_outcome(&self, outcome: &WorkerOutcome) -> Result<(), NodeResponseError> {
        match (self, outcome) {
            (Self::Worker { output: expected }, WorkerOutcome::Verified { output, .. }) => expected
                .validate_value(output)
                .map_err(|error| NodeResponseError::new(format!("output {error}"))),
            (
                Self::Verifier {
                    output: expected_output,
                    signals: expected_signals,
                    diagnostic: expected_diagnostic,
                },
                WorkerOutcome::Verifier {
                    output,
                    signals,
                    diagnostic,
                    ..
                },
            ) => {
                expected_output
                    .validate_value(output)
                    .map_err(|error| NodeResponseError::new(format!("output {error}")))?;
                expected_diagnostic
                    .validate_value(diagnostic)
                    .map_err(|error| NodeResponseError::new(format!("diagnostic {error}")))?;
                let bounded_review = review::payload_has_criteria(expected_diagnostic);
                if bounded_review {
                    // Only the compact verdict contract owns the shape caps. Specialist review
                    // templates also publish `findings` as ordinary output, and their complete
                    // finding list must survive.
                    review::validate_review_value("diagnostic", diagnostic)
                        .map_err(NodeResponseError::new)?;
                    if review::payload_has_findings(expected_output) {
                        review::validate_review_value("output", output)
                            .map_err(NodeResponseError::new)?;
                    }
                }
                validate_signals(expected_signals, signals, bounded_review)
            }
            _ => Err(NodeResponseError::new(
                "final response does not match the node role".to_owned(),
            )),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NodeResponseError {
    message: Box<str>,
    truncated: bool,
    rejected: Option<Box<str>>,
}

impl NodeResponseError {
    /// Complete transient diagnostic, for credential redaction before public truncation.
    pub(crate) fn diagnostic(&self) -> &str {
        &self.message
    }

    /// True only when the provider reply itself ended before its JSON document completed.
    pub(crate) fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Bounded excerpt of the rejected provider reply, retained for the exhausted review
    /// receipt without exposing an unbounded body.
    pub(crate) fn rejected(&self) -> Option<&str> {
        self.rejected.as_deref()
    }

    fn new(message: String) -> Self {
        // Keep original text transiently until the provider can redact credentials. Display
        // bounds correction prompts; public diagnostics are bounded only after redaction.
        Self {
            message: message.into_boxed_str(),
            truncated: false,
            rejected: None,
        }
    }

    fn with_rejected(mut self, response: &str) -> Self {
        // Keep the complete reply until the lane's credentials can be redacted: bounding first
        // would let a credential that straddles the cut survive as an unmatched prefix.
        self.rejected = Some(response.into());
        self
    }

    fn mark_truncated(mut self) -> Self {
        self.truncated = true;
        self
    }
}

fn bounded_response_excerpt(response: &str) -> String {
    const MAX_REJECTED_RESPONSE_CHARS: usize = 1_024;
    let mut excerpt = String::new();
    for character in response.chars().take(MAX_REJECTED_RESPONSE_CHARS) {
        excerpt.push(if character.is_control() {
            ' '
        } else {
            character
        });
    }
    if response.chars().count() > MAX_REJECTED_RESPONSE_CHARS {
        excerpt.push_str("...");
    }
    excerpt
}

/// How a lane's final message ended, independent of whether it parses as the expected response.
/// The lane reports it directly so an empty or length-stopped turn is a named attempt outcome
/// instead of a generic malformed reply; a lane with no native stop signal reports `Complete` and
/// leaves the reply's own shape to decide.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TurnOutcome {
    #[default]
    Complete,
    Empty,
    Length,
}

impl TurnOutcome {
    /// Reads the lane's own stop reason for an output-limit cut. Lanes spell it differently:
    /// OpenAI-compatible streams (Pi, Codex, Copilot, Hermes, OpenCode) report `length`, while
    /// Claude Code reports `max_tokens`. Both are the same outcome, so a receipt or terminal reason
    /// never depends on which lane ran the review; matching is case-insensitive.
    pub(crate) fn from_stop_reason(stop: Option<&str>) -> Self {
        stop.filter(|stop| {
            LENGTH_STOP_REASONS
                .iter()
                .any(|candidate| stop.trim().eq_ignore_ascii_case(candidate))
        })
        .map_or(Self::Complete, |_| Self::Length)
    }
}

/// Native spellings of an output-limit stop, one per provider family.
pub(crate) const LENGTH_STOP_REASONS: [&str; 2] = ["length", "max_tokens"];

/// What the provider reported about one turn, attached to a review attempt record. Every field is
/// optional because a lane may have no native value for it; unknown evidence stays absent instead
/// of being estimated.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct TurnEvidence {
    pub(crate) outcome: TurnOutcome,
    pub(crate) stop_reason: Option<String>,
    pub(crate) output_tokens: Option<TokenCount>,
    /// The provider's reasoning share of its output, kept separately from the neutral output
    /// counter so a review receipt can show why a turn spent its limit before emitting a verdict.
    pub(crate) reasoning_tokens: Option<TokenCount>,
    pub(crate) final_message_bytes: usize,
    pub(crate) envelope_fault: Option<EnvelopeFault>,
}

pub(crate) enum AgentResponse {
    Complete(WorkerOutcome),
    Correction {
        prompt: String,
        diagnostic: NodeResponseError,
        evidence: TurnEvidence,
        /// The schema dialect this turn's prompt supplied, so a verdict-only retry renders the
        /// same shape the provider was given.
        dialect: ProviderSchemaDialect,
    },
}

impl AgentResponse {
    /// Adds the lane's native turn evidence to a correction. The prompt and diagnostic already
    /// carry the mechanical fault; this is the provider's own account of the turn. A lane that
    /// reports no final-message size keeps the size measured from the judged reply.
    pub(crate) fn with_evidence(mut self, turn: TurnEvidence) -> Self {
        if let Self::Correction { evidence, .. } = &mut self {
            if turn.outcome != TurnOutcome::Complete {
                evidence.outcome = turn.outcome;
            } else if evidence.outcome == TurnOutcome::Complete
                && TurnOutcome::from_stop_reason(turn.stop_reason.as_deref()) == TurnOutcome::Length
            {
                // A lane that only forwards the native stop reason still names an output-limit cut.
                evidence.outcome = TurnOutcome::Length;
            }
            evidence.stop_reason = turn.stop_reason;
            evidence.output_tokens = turn.output_tokens;
            evidence.reasoning_tokens = turn.reasoning_tokens;
            if turn.final_message_bytes > 0 {
                evidence.final_message_bytes = turn.final_message_bytes;
            }
        }
        self
    }

    pub(crate) fn correction_error(&self) -> Option<NodeRunnerError> {
        match self {
            Self::Correction { diagnostic, .. } => Some(NodeRunnerError::DriverDetail(format!(
                "final output rejected: {}",
                diagnostic.diagnostic()
            ))),
            Self::Complete(_) => None,
        }
    }
}

struct ReviewState {
    contract: NodeResponseContract,
    head_revision: Option<String>,
    /// The checkout the reviewer read, used only when the input declares no review scope.
    workspace: Option<PathBuf>,
    /// The lane's own credentials, redacted from every stored or emitted rejection detail.
    redactions: Vec<String>,
    reduced_input: String,
    records: Vec<review::AttemptRecord>,
}

/// Test-only review provenance, grouped so the constructor keeps a small parameter list.
#[cfg(test)]
pub(crate) struct ReviewProvenance<'a> {
    pub(crate) head_revision: Option<String>,
    pub(crate) workspace: Option<&'a Path>,
    pub(crate) redactions: Vec<String>,
}

pub(crate) struct AgentResponseState {
    prompt: String,
    corrections: usize,
    /// The lane's own credentials, redacted from every emitted or stored rejection text even when
    /// this turn is not a bounded review.
    redactions: Vec<String>,
    review: Option<ReviewState>,
}

impl AgentResponseState {
    /// Builds response state that also owns the bounded review retry ladder and its receipt.
    ///
    /// The workspace and the lane's credential set travel with the state because a rejected
    /// provider reply is recorded inside this turn, before delivery could name either.
    pub(crate) fn new_for(
        invocation: &super::DriverInvocation,
        prompt: String,
        workspace: Option<&Path>,
        redactions: Vec<String>,
    ) -> Self {
        let redactions = crate::native_v2_capsule::provider_process::redaction_values(
            redactions.iter().map(String::as_str),
        );
        Self {
            prompt,
            corrections: 0,
            redactions: redactions.clone(),
            review: invocation
                .response
                .is_bounded_review()
                .then(|| ReviewState {
                    contract: invocation.response.clone(),
                    head_revision: review::head_revision(&invocation.node.input),
                    workspace: workspace.map(Path::to_owned),
                    redactions,
                    reduced_input: review::reduced_input_json(&invocation.node.input),
                    records: Vec::new(),
                }),
        }
    }

    #[cfg(test)]
    pub(crate) fn new_review(
        contract: NodeResponseContract,
        input: &Value,
        prompt: String,
        provenance: ReviewProvenance<'_>,
    ) -> Self {
        let redactions = crate::native_v2_capsule::provider_process::redaction_values(
            provenance.redactions.iter().map(String::as_str),
        );
        Self {
            prompt,
            corrections: 0,
            redactions: redactions.clone(),
            review: Some(ReviewState {
                contract,
                head_revision: provenance.head_revision,
                workspace: provenance.workspace.map(Path::to_owned),
                redactions,
                reduced_input: review::reduced_input_json(input),
                records: Vec::new(),
            }),
        }
    }

    /// Test-only state without a review ladder, for exercising redaction of a non-review turn.
    #[cfg(test)]
    pub(crate) fn new_plain(prompt: String, redactions: Vec<String>) -> Self {
        Self {
            prompt,
            corrections: 0,
            redactions: crate::native_v2_capsule::provider_process::redaction_values(
                redactions.iter().map(String::as_str),
            ),
            review: None,
        }
    }

    pub(crate) fn prompt(&self) -> &str {
        &self.prompt
    }

    pub(crate) fn corrections_exhausted(&self) -> bool {
        self.corrections == MAX_OUTPUT_CORRECTIONS
    }

    pub(crate) fn replace_prompt(&mut self, prompt: String) {
        self.prompt = prompt;
    }

    pub(crate) async fn accept(
        &mut self,
        provider: &str,
        control: &DriverControl,
        response: AgentResponse,
    ) -> Result<Option<WorkerOutcome>, NodeRunnerError> {
        match response {
            AgentResponse::Complete(outcome) => Ok(Some(outcome)),
            AgentResponse::Correction {
                diagnostic,
                evidence,
                ..
            } if self.corrections_exhausted() => {
                if let Some(review) = &mut self.review {
                    let (reason, detail) =
                        review_rejection(&diagnostic, &evidence, &review.redactions);
                    review.records.push(review::AttemptRecord::new(
                        1 + MAX_OUTPUT_CORRECTIONS,
                        reason,
                        &evidence,
                        detail,
                    ));
                    if review::is_unreadable(reason) {
                        let synthesized = review.contract.truncated_outcome(
                            &format!(
                                "{}{reason}: the review verdict stayed unreadable after {} named \
                                 attempts; the delivered head is kept for a follow-up",
                                review::TRUNCATION_OUTCOME_PREFIX,
                                1 + MAX_OUTPUT_CORRECTIONS
                            ),
                            reason,
                        );
                        // The receipt describes an outcome this contract can actually route. A
                        // contract with no truncation signal settles as malformed instead, so it
                        // must not first log a receipt for a delivery it cannot report.
                        if let Some(outcome) = synthesized {
                            let (head, source) = match review.head_revision.clone() {
                                Some(head) => (Some(head), "reviewScope"),
                                None => (
                                    review::workspace_revision(review.workspace.as_deref()).await,
                                    "workspace",
                                ),
                            };
                            let receipt =
                                review::truncation_receipt(head, source, reason, &review.records);
                            control
                                .emit(LiveOutput::new(
                                    LiveOutputStream::Output,
                                    format!("review_receipt {receipt}"),
                                )?)
                                .await?;
                            return Ok(Some(outcome));
                        }
                    }
                }
                let detail = format!(
                    "{provider} final output remained malformed after two corrections: {}",
                    diagnostic.diagnostic()
                );
                let detail = crate::native_v2_capsule::provider_process::safe_provider_text(
                    &detail,
                    &self.redactions,
                );
                let detail = super::bounded_log_text(
                    detail,
                    crate::native_v2_capsule::provider_process::text::LIVE_LINE_BYTES,
                );
                control
                    .emit(LiveOutput::new(LiveOutputStream::System, detail)?)
                    .await?;
                Ok(Some(WorkerOutcome::malformed()))
            }
            AgentResponse::Correction {
                prompt,
                diagnostic,
                evidence,
                dialect,
            } => {
                self.corrections += 1;
                if let Some(review) = &mut self.review {
                    let (reason, detail) =
                        review_rejection(&diagnostic, &evidence, &review.redactions);
                    let attempt = self.corrections;
                    let ladder = review::attempt_after(attempt, reason);
                    review.records.push(review::AttemptRecord::new(
                        attempt, reason, &evidence, detail,
                    ));
                    control
                        .emit(LiveOutput::new(
                            LiveOutputStream::System,
                            review_attempt_notice(provider, attempt, ladder, reason),
                        )?)
                        .await?;
                    self.prompt = match ladder {
                        review::ReviewAttempt::VerdictOnly => {
                            review::verdict_only_prompt(review::VerdictOnlyRequest {
                                contract: &review.contract,
                                error: &diagnostic,
                                attempt: ladder,
                                reason,
                                dialect,
                            })
                        }
                        review::ReviewAttempt::ReducedInput => {
                            format!(
                                "Review attempt ({}) with reduced input: answer only with the bounded \
                             verdict object. Never quote a diff, log, or file body.\nInput \
                             summary:\n{}\n{prompt}",
                                ladder.label(),
                                review.reduced_input
                            )
                        }
                    };
                } else {
                    self.prompt = prompt;
                }
                Ok(None)
            }
        }
    }
}

fn review_attempt_notice(
    provider: &str,
    attempt: usize,
    ladder: review::ReviewAttempt,
    reason: &str,
) -> String {
    format!(
        "{provider} review attempt {attempt} of {} ({}) after {reason}",
        1 + MAX_OUTPUT_CORRECTIONS,
        ladder.label()
    )
}

/// One rejection detail shared by the correction prompt and the exhausted-run receipt. The named
/// outcome keys on the provider's own stop reason first, because a reply cut at the output limit
/// is a length outcome even when its partial text as delivered is also empty or unclosed. Each
/// lane's spelling of that stop (`length` or `max_tokens`) is normalized by `TurnOutcome`.
fn review_rejection(
    diagnostic: &NodeResponseError,
    evidence: &TurnEvidence,
    redactions: &[String],
) -> (&'static str, String) {
    let reason = match evidence.outcome {
        TurnOutcome::Length => review::LENGTH_REASON,
        TurnOutcome::Empty => review::EMPTY_REASON,
        TurnOutcome::Complete => {
            if TurnOutcome::from_stop_reason(evidence.stop_reason.as_deref()) == TurnOutcome::Length
            {
                review::LENGTH_REASON
            } else if evidence.envelope_fault == Some(EnvelopeFault::Empty)
                || diagnostic
                    .rejected()
                    .is_some_and(|rejected| rejected.trim().is_empty())
            {
                review::EMPTY_REASON
            } else if diagnostic.is_truncated() {
                review::UNFINISHED_REASON
            } else {
                review::failure_reason(diagnostic.diagnostic())
            }
        }
    };
    (
        reason,
        review::correction_detail(reason, diagnostic, redactions),
    )
}

/// The truncation label a contract actually declares. Fresh templates offer the three named
/// outcomes; a saved graph may predate them and offer only `["false", "true"]`, so the first
/// truthy label stands in rather than reporting a label none of its guards can read.
fn truncation_label<'a>(labels: &'a NonEmptyEnumSet, reason: &'a str) -> Option<&'a str> {
    if labels.values().iter().any(|label| label.as_str() == reason) {
        return Some(reason);
    }
    labels
        .values()
        .iter()
        .map(EnumLabel::as_str)
        .find(|label| *label != "false")
}

#[cfg(test)]
fn resolve_agent_response(
    contract: &NodeResponseContract,
    response: &str,
) -> Result<AgentResponse, NodeRunnerError> {
    resolve_agent_response_with_dialect(contract, response, ProviderSchemaDialect::Standard, None)
}

pub(crate) fn resolve_agent_response_with_delivery(
    contract: &NodeResponseContract,
    response: &str,
    delivery: ResponseDelivery,
    workspace: Option<FilepathContext<'_>>,
) -> Result<AgentResponse, NodeRunnerError> {
    resolve_agent_response_rendering(
        contract,
        response,
        CorrectionRendering::Contract(delivery, ProviderSchemaDialect::Standard),
        workspace,
    )
}

pub(crate) fn resolve_agent_response_with_dialect(
    contract: &NodeResponseContract,
    response: &str,
    dialect: ProviderSchemaDialect,
    workspace: Option<FilepathContext<'_>>,
) -> Result<AgentResponse, NodeRunnerError> {
    resolve_agent_response_rendering(
        contract,
        response,
        CorrectionRendering::Contract(ResponseDelivery::Message, dialect),
        workspace,
    )
}

/// Resolves a response whose prompt carried the provider schema rather than the ephemeral contract
/// object, so a rejection restates that same schema instead of the contract.
pub(crate) fn resolve_agent_response_with_schema(
    contract: &NodeResponseContract,
    response: &str,
    dialect: ProviderSchemaDialect,
    workspace: Option<FilepathContext<'_>>,
) -> Result<AgentResponse, NodeRunnerError> {
    resolve_agent_response_rendering(
        contract,
        response,
        CorrectionRendering::Schema(dialect),
        workspace,
    )
}

/// Which response representation a correction turn restates. The initial prompt and every
/// correction must agree so the provider never sees the contract and the schema together.
#[derive(Clone, Copy)]
enum CorrectionRendering {
    Contract(ResponseDelivery, ProviderSchemaDialect),
    Schema(ProviderSchemaDialect),
}

fn resolve_agent_response_rendering(
    contract: &NodeResponseContract,
    response: &str,
    correction: CorrectionRendering,
    workspace: Option<FilepathContext<'_>>,
) -> Result<AgentResponse, NodeRunnerError> {
    let dialect = match correction {
        CorrectionRendering::Contract(_, dialect) | CorrectionRendering::Schema(dialect) => dialect,
    };
    let (parsed, fault) = match parse_provider_envelope(response) {
        Ok(mut semantic_response) => {
            if dialect == ProviderSchemaDialect::OpenAiStrict {
                contract.normalize_openai_response(&mut semantic_response);
            }
            (
                contract
                    .parse_agent_value(semantic_response)
                    .and_then(|outcome| {
                        if let Some(workspace) = workspace {
                            contract.validate_filepaths(&outcome, workspace)?;
                        }
                        Ok(outcome)
                    }),
                None,
            )
        }
        Err(error) => (Err(error), envelope_fault(response)),
    };
    Ok(match parsed {
        Ok(outcome) => AgentResponse::Complete(outcome),
        Err(error) => {
            let mut error = error.with_rejected(response);
            if fault == Some(EnvelopeFault::Unterminated) {
                error = error.mark_truncated();
            }
            let prompt = match correction {
                CorrectionRendering::Contract(delivery, _) => {
                    render_agent_correction(contract, &error, fault, delivery)?
                }
                CorrectionRendering::Schema(dialect) => {
                    render_agent_correction_with_schema(contract, &error, fault, dialect)?
                }
            };
            AgentResponse::Correction {
                prompt,
                diagnostic: error,
                evidence: TurnEvidence {
                    final_message_bytes: response.len(),
                    envelope_fault: fault,
                    ..TurnEvidence::default()
                },
                dialect,
            }
        }
    })
}

fn parse_provider_envelope(response: &str) -> Result<Value, NodeResponseError> {
    let envelope: ProviderResponseEnvelope = serde_json::from_str(response).map_err(|error| {
        NodeResponseError::new(format!(
            "provider response must be exactly an object containing response: {error}"
        ))
    })?;
    Ok(envelope.response)
}

/// Envelope-level syntactic fault, detected only after the envelope failed to parse.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EnvelopeFault {
    Empty,
    LeadingText,
    Unterminated,
    TrailingContent,
}

impl EnvelopeFault {
    fn problem(self) -> &'static str {
        match self {
            Self::Empty => "The reply was empty. Return the JSON object shown below.",
            Self::LeadingText => {
                "The reply began with text before the JSON object. Start the reply with the opening \
                 brace of the object; put no explanation, heading, or code fence before it."
            }
            Self::Unterminated => {
                "The reply ended before the JSON object was complete. Close every object and array \
                 you open; the expected shape below shows every closing brace the reply must end \
                 with."
            }
            Self::TrailingContent => {
                "The reply continued after one complete JSON object, for example with a second copy \
                 of it. Return the object exactly once and nothing after it."
            }
        }
    }
}

fn envelope_fault(response: &str) -> Option<EnvelopeFault> {
    let trimmed = response.trim();
    if trimmed.is_empty() {
        return Some(EnvelopeFault::Empty);
    }
    if !trimmed.starts_with('{') {
        return Some(EnvelopeFault::LeadingText);
    }
    let mut stream = serde_json::Deserializer::from_str(trimmed).into_iter::<Value>();
    match stream.next() {
        Some(Err(error)) if error.classify() == serde_json::error::Category::Eof => {
            Some(EnvelopeFault::Unterminated)
        }
        Some(Ok(_)) if stream.byte_offset() < trimmed.len() => Some(EnvelopeFault::TrailingContent),
        _ => None,
    }
}

#[cfg(test)]
#[path = "response/tests.rs"]
mod tests;
