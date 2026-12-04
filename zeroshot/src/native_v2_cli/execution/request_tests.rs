use std::sync::Mutex;

use openengine_cluster_protocol::{
    RequestResolution, RunAttachEventNotification, RunResumeFrom, RunSuspension,
    UnixTimestampMillis,
};
use serde_json::json;

use super::*;
use crate::native_v2_cli::tests::support::FakeSubscription;
use crate::native_v2_cli::{
    CliRunForceResult, CliRunListResult, CliRunStatusResult, PreparedRunRequest, TargetAdd,
};

struct RequestBackend {
    suspension: RunSuspension,
    now: UnixTimestampMillis,
    resumes: Mutex<Vec<RunResumeParams>>,
    resolution: Mutex<Option<RequestResolution>>,
    refusal: Option<&'static str>,
    successor: Option<&'static str>,
    target: Option<&'static str>,
    preparing_reads: usize,
    unavailable_preparation: bool,
    running_reads: usize,
    suspend_before_live_answer: bool,
    head_parts: Vec<RunId>,
    status_reads: Mutex<Vec<RunStatusParams>>,
    rejected_answers: Mutex<Vec<(RunSelector, serde_json::Value)>>,
}

impl RequestBackend {
    fn new(client_ahead: bool, expired: bool) -> Self {
        let client_now = crate::native_v2_runner::current_timestamp().get();
        let expires_at = if client_ahead {
            client_now - 3_600_000
        } else {
            client_now + 3_600_000
        };
        Self {
            suspension: serde_json::from_value(json!({
                "reason":"request", "node":"approval", "createdAt":expires_at - 60_000,
                "request":{"id":"question", "text":"Approve?",
                    "signals":{"decision":["approved","rejected"]},
                    "output":{"kind":"record","fields":{}}, "expiresAt":expires_at}
            }))
            .expect("request"),
            now: UnixTimestampMillis::new(if expired { expires_at } else { expires_at - 1 })
                .expect("time"),
            resumes: Mutex::default(),
            resolution: Mutex::default(),
            refusal: None,
            successor: None,
            target: Some("remote"),
            preparing_reads: 0,
            unavailable_preparation: false,
            running_reads: 0,
            suspend_before_live_answer: false,
            head_parts: Default::default(),
            status_reads: Mutex::default(),
            rejected_answers: Mutex::default(),
        }
    }
}

#[async_trait::async_trait]
impl NativeV2CliBackend for RequestBackend {
    type Watch = FakeSubscription<CliRunWatchEventNotification>;
    type Logs = FakeSubscription<RunLogEventNotification>;
    type Attach = FakeSubscription<RunAttachEventNotification>;

    async fn target_add(&self, _: TargetAdd) -> Result<(), NativeV2CliError> {
        unreachable!()
    }
    async fn target_login(&self, _: &str) -> Result<(), NativeV2CliError> {
        unreachable!()
    }
    async fn run_submit(
        &self,
        _: Option<&str>,
        _: PreparedRunRequest,
    ) -> Result<openengine_cluster_protocol::RunSubmitResult, NativeV2CliError> {
        unreachable!()
    }
    async fn run_list(
        &self,
        _: Option<&str>,
        _: RunListParams,
    ) -> Result<CliRunListResult, NativeV2CliError> {
        unreachable!()
    }
    async fn run_watch(
        &self,
        _: Option<&str>,
        _: RunWatchParams,
    ) -> Result<Self::Watch, NativeV2CliError> {
        unreachable!()
    }
    async fn run_logs(
        &self,
        _: Option<&str>,
        _: RunLogsParams,
    ) -> Result<Self::Logs, NativeV2CliError> {
        Err(NativeV2CliError::Usage("no test logs".to_owned()))
    }
    async fn run_attach(
        &self,
        _: Option<&str>,
        _: RunAttachParams,
    ) -> Result<Self::Attach, NativeV2CliError> {
        unreachable!()
    }
    async fn run_force(
        &self,
        _: Option<&str>,
        _: RunForceParams,
    ) -> Result<CliRunForceResult, NativeV2CliError> {
        unreachable!()
    }

    async fn run_status(
        &self,
        target: Option<&str>,
        params: RunStatusParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError> {
        assert_eq!(target, self.target);
        let mut reads = self.status_reads.lock().expect("status requests");
        let current = self
            .head_parts
            .get(reads.len())
            .cloned()
            .unwrap_or_else(|| RunId::new("original"));
        let selected = params.part_id.clone().unwrap_or_else(|| current.clone());
        reads.push(params);
        let mut status = serde_json::to_value(&self.suspension).expect("suspension JSON");
        if reads.len() <= self.preparing_reads {
            status = json!({"phase":"admitted"});
        } else if reads.len() <= self.running_reads {
            status = json!({"phase":"running","activeExecutions":[]});
        } else {
            status["phase"] = json!("suspended");
        }
        let mut status: CliRunStatusResult = serde_json::from_value(json!({"partId":selected,"currentPartId":current,"runId":"original", "title":"Request", "size":"host", "atCursor":"v2:1", "status":status})).expect("status");
        if reads.len() <= self.preparing_reads {
            status.workspace_recovery.resumed_from = Some(RunId::new("parent"));
            if self.unavailable_preparation {
                status.controller = Some(openengine_cluster_protocol::ControllerObservation {
                    state: openengine_cluster_protocol::ControllerState::Lost,
                    observed_at: self.now,
                });
            }
        }
        status.workspace_recovery.successor_run_id = self.successor.map(RunId::new);
        Ok(status)
    }

    async fn run_resume_status(
        &self,
        target: Option<&str>,
        params: RunStatusParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError> {
        let status = self.run_status(target, params).await?;
        if matches!(
            status.status,
            CliRunStatus::Target(RunStatus::Running { .. })
        ) {
            return Err(NativeV2CliError::Usage(
                "run cannot be resumed: it is still running".into(),
            ));
        }
        Ok(status)
    }

    async fn authorize_resume_connection_requirements(
        &self,
        _: Option<&str>,
        _: &RunId,
        requirements: openengine_cluster_protocol::RunConnectionRequirements,
    ) -> Result<openengine_cluster_protocol::RunConnectionRequirements, NativeV2CliError> {
        assert!(
            self.status_reads.lock().unwrap().len() > self.running_reads,
            "live answers must not enter successor credential selection"
        );
        Ok(requirements)
    }

    async fn run_resume(
        &self,
        target: Option<&str>,
        params: RunResumeParams,
        discard: bool,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, NativeV2CliError> {
        assert_eq!(target, self.target);
        assert!(!discard);
        self.resumes.lock().expect("resumes").push(params.clone());
        if params.is_live_answer() && self.suspend_before_live_answer {
            return Err(NativeV2CliError::Remote {
                code: openengine_cluster_protocol::RUN_CONFLICT.into(),
                message: "request needs a suspended continuation".into(),
                details: None,
            });
        }
        if let Some(message) = self.refusal {
            return Err(request_error(message));
        }
        assert!(matches!(params.from, Some(RunResumeFrom::Answer { .. })));
        let resolution =
            crate::native_v2_request::resolve(&self.suspension, params.from.as_ref(), self.now)
                .map_err(request_error)?;
        let expired = matches!(resolution, RequestResolution::Expiry { .. });
        *self.resolution.lock().expect("resolution") = Some(resolution);
        if expired {
            return Err(request_error(format!(
                "request expired; successor {}",
                params.successor_run_id.as_str()
            )));
        }
        Ok(openengine_cluster_protocol::RunResumeResult {
            current_part_id: params.successor_run_id,
            run_id: params.run_id,
            resumed_from: params.part_id,
        })
    }

    async fn release_rejected_answer_uploads(
        &self,
        run: &RunSelector,
        _request_id: Option<&openengine_cluster_protocol::VectorId>,
        output: &serde_json::Value,
    ) -> Result<(), NativeV2CliError> {
        self.rejected_answers
            .lock()
            .expect("rejected answers")
            .push((run.clone(), output.clone()));
        Ok(())
    }
}

async fn answer(
    backend: &RequestBackend,
    path: std::path::PathBuf,
) -> (Result<CliOutcome, NativeV2CliError>, Vec<u8>) {
    let mut output = Vec::new();
    let result = execute_answer(
        (
            RunSelector {
                controller: Default::default(),
                target: Some("remote".to_owned()),
                part_id: None,
                run_id: RunId::new("original"),
            },
            path,
            false,
            None,
        ),
        &CliExecutionContext::new(backend, &|_| None),
        &mut crate::native_v2_cli::NeverDetach,
        &mut output,
    )
    .await;
    (result, output)
}

#[tokio::test]
async fn named_target_request_deadline_uses_controller_clock_and_preserves_valid_answers() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("answer.json");
    std::fs::write(&path, r#"{"signals":{"decision":"approved"},"output":{}}"#)
        .expect("answer file");
    for client_ahead in [true, false] {
        let backend = RequestBackend::new(client_ahead, false);
        let (result, output) = answer(&backend, path.clone()).await;
        assert_eq!(
            result.expect("answer accepted before controller deadline"),
            CliOutcome::Completed
        );
        let resumes = backend.resumes.lock().expect("resumes");
        assert_eq!(resumes.len(), 1);
        assert_eq!(
            serde_json::to_value(&resumes[0].from).expect("answer"),
            json!({"kind":"answer","signals":{"decision":"approved"},"output":{}})
        );
        let receipt: serde_json::Value = serde_json::from_slice(&output).expect("resume receipt");
        assert_eq!(receipt["runId"], "original");
        assert_eq!(
            receipt["currentPartId"],
            resumes[0].successor_run_id.as_str()
        );
        assert_eq!(receipt["resumedFromPartId"], "original");
        assert!(matches!(
            *backend.resolution.lock().expect("resolution"),
            Some(RequestResolution::Answer { .. })
        ));
    }
}

#[tokio::test]
async fn named_target_request_expiry_precedes_file_errors_despite_client_clock_skew() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("answer.json");
    let oversized = "x".repeat(openengine_cluster_protocol::MAX_VECTOR_RESPONSE_BYTES + 1);
    let oversized_result = json!({"signals":{"decision":"approved"},"output":{"feedback":"x".repeat(crate::v2_run_ledger::MAX_EVENT_BYTES)}}).to_string();
    for contents in [
        Some("{"),
        Some(r#"{"extra":true}"#),
        Some(r#"{"signals":{},"output":{}}"#),
        Some(oversized.as_str()),
        Some(oversized_result.as_str()),
        None,
    ] {
        if let Some(contents) = contents {
            std::fs::write(&path, contents).expect("answer file");
        } else {
            std::fs::remove_file(&path).expect("remove answer file");
        }
        for client_ahead in [true, false] {
            let backend = RequestBackend::new(client_ahead, true);
            let (result, output) = answer(&backend, path.clone()).await;
            let error = result.expect_err("expired answer");
            let resumes = backend.resumes.lock().expect("resumes");
            assert_eq!(resumes.len(), 1);
            assert!(output.is_empty());
            assert!(
                matches!(error, NativeV2CliError::Remote { ref code, ref message, .. } if code == "invalid_request" && message.starts_with("request expired; successor ") && message.contains(resumes[0].successor_run_id.as_str()))
            );
            assert!(matches!(
                *backend.resolution.lock().expect("resolution"),
                Some(RequestResolution::Expiry { request_id: None })
            ));
        }
    }
}

#[tokio::test]
async fn pending_target_request_refuses_malformed_files_without_admission_and_keeps_the_path() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("answer.json");
    for (contents, offending) in [
        (Some("{"), "answer file: $: EOF while parsing an object"),
        (
            Some(r#"{"extra":true}"#),
            "answer file: $.extra is undeclared",
        ),
        (
            Some(r#"{"signals":{"decision":1},"output":{}}"#),
            "answer file: $.signals.decision must be a label string",
        ),
        (
            Some(r#"{"signals":{"decision":"approved"}}"#),
            "answer file: $.output is required",
        ),
        (None, "answer file: $: cannot read answer file: "),
    ] {
        if let Some(contents) = contents {
            std::fs::write(&path, contents).expect("answer file");
        } else {
            std::fs::remove_file(&path).expect("remove answer file");
        }
        let backend = RequestBackend::new(false, false);
        let (result, output) = answer(&backend, path.clone()).await;
        // The placeholder's own refusal ($.signals.decision is required) is not printed.
        assert!(
            matches!(result.expect_err("invalid file"), NativeV2CliError::Remote { code, message, .. } if code == "invalid_request" && message.starts_with(offending))
        );
        assert!(backend.resolution.lock().expect("resolution").is_none());
        assert!(output.is_empty());
    }
}

#[tokio::test]
async fn named_target_request_preserves_controller_refusals() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("answer.json");
    std::fs::write(&path, r#"{"signals":{"decision":"approved"},"output":{}}"#)
        .expect("answer file");
    let mut backend = RequestBackend::new(true, false);
    backend.refusal = Some("original authorization refuses these connection values");
    let (result, _) = answer(&backend, path.clone()).await;
    assert!(
        matches!(result.expect_err("refusal"), NativeV2CliError::Remote { message, .. } if Some(message.as_str()) == backend.refusal)
    );
    std::fs::write(&path, r#"{"extra":true}"#).expect("answer file");
    backend.refusal = Some("run already has successor next");
    let (result, _) = answer(&backend, path).await;
    assert!(
        matches!(result.expect_err("refusal"), NativeV2CliError::Remote { message, .. } if message == "run already has successor next; answer file: $.extra is undeclared")
    );
}

#[tokio::test]
async fn default_resume_of_a_request_names_the_successor_before_answer() {
    for (successor, expected) in [
        (None, "run requires zeroshot answer original --input FILE"),
        (Some("next"), "run already has successor next"),
    ] {
        let mut backend = RequestBackend::new(false, false);
        backend.successor = successor;
        let mut output = Vec::new();
        let error = execute_resume(
            RunResumeCommand {
                api_observed_part: None,
                api_require_operation_key: false,
                operation_key: None,
                runtime: None,
                run: RunSelector {
                    controller: Default::default(),
                    target: Some("remote".to_owned()),
                    part_id: None,
                    run_id: RunId::new("original"),
                },
                from: None,

                discard_workspace_changes: false,
                forward_github_token: false,
            },
            &CliExecutionContext::new(&backend, &|_| panic!("credentials resolved")),
            &mut crate::native_v2_cli::NeverDetach,
            &mut output,
        )
        .await
        .expect_err("resume refused");
        let (NativeV2CliError::Usage(message) | NativeV2CliError::Remote { message, .. }) = error
        else {
            panic!("unexpected refusal {error}");
        };
        assert_eq!(message, expected);
        assert!(backend.resumes.lock().expect("resumes").is_empty());
        assert!(output.is_empty());
    }
}

#[tokio::test]
async fn answer_keeps_the_observed_question_part_if_the_head_changes_before_resume() {
    let file = tempfile::NamedTempFile::new().expect("answer file");
    for next_head in ["question-part", "new-part"] {
        let mut backend = RequestBackend::new(false, false);
        let RunSuspension::Request { request, .. } = &mut backend.suspension else {
            panic!("request");
        };
        request.output = serde_json::from_value(json!({"kind":"record","fields":{
            "file":{"required":false,"type":{"kind":"filepath"}}
        }}))
        .expect("file schema");
        let answer_output = if next_head == "question-part" {
            json!({})
        } else {
            json!({"file":{"kind":"staged","runId":"private-upload","operation":"answer"}})
        };
        std::fs::write(
            file.path(),
            serde_json::to_vec(&json!({"signals":{"decision":"approved"},"output":answer_output}))
                .expect("answer JSON"),
        )
        .expect("write answer");
        backend.head_parts = [RunId::new("question-part"), RunId::new(next_head)].into();
        let command = crate::native_v2_cli::parse_native_v2_args(
            ["answer", "original", "--target", "remote", "--input"]
                .into_iter()
                .map(std::ffi::OsString::from)
                .chain([file.path().as_os_str().to_owned()]),
        )
        .expect("answer command");
        let mut output = Vec::new();
        let result = execute_native_v2_cli(
            command,
            &backend,
            &mut crate::native_v2_cli::NeverDetach,
            &mut output,
        )
        .await;
        let reads = backend.status_reads.lock().expect("status reads");
        assert_eq!(reads.len(), 2);
        assert_eq!(reads[0], RunStatusParams::new(RunId::new("original")));
        assert_eq!(reads[1].run_id.as_str(), "original");
        assert_eq!(
            reads[1].part_id.as_ref().map(RunId::as_str),
            Some("question-part")
        );
        let resumes = backend.resumes.lock().expect("resume requests");
        if next_head == "question-part" {
            assert_eq!(
                result.expect("single accepted answer"),
                CliOutcome::Completed
            );
            assert_eq!(resumes.len(), 1);
            assert_eq!(resumes[0].run_id.as_str(), "original");
            assert_eq!(resumes[0].part_id.as_str(), "question-part");
            let receipt: serde_json::Value =
                serde_json::from_slice(&output).expect("answer receipt");
            assert_eq!(receipt["runId"], "original");
            assert_eq!(
                receipt["currentPartId"],
                resumes[0].successor_run_id.as_str()
            );
            assert_eq!(receipt["resumedFromPartId"], "question-part");
            assert!(
                backend
                    .rejected_answers
                    .lock()
                    .expect("rejected answers")
                    .is_empty()
            );
        } else {
            assert!(
                matches!(result.expect_err("part changed"), NativeV2CliError::Remote {code,details,..}
                if code == openengine_cluster_protocol::RUN_CONFLICT && details == Some(json!({"currentPartId":"new-part"})))
            );
            assert!(output.is_empty());
            assert!(resumes.is_empty());
            assert!(backend.resolution.lock().expect("resolution").is_none());
            let rejected = backend.rejected_answers.lock().expect("rejected answers");
            assert_eq!(rejected.len(), 1);
            assert_eq!(rejected[0].0.run_id.as_str(), "original");
            assert_eq!(
                rejected[0].0.part_id.as_ref().map(RunId::as_str),
                Some("question-part")
            );
            assert_eq!(rejected[0].1, answer_output);
        }
    }
}

#[tokio::test]
async fn addressed_cli_answers_use_the_current_part_and_retry_its_suspension() {
    let answer = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        answer.path(),
        r#"{"signals":{"decision":"approved"},"output":{}}"#,
    )
    .unwrap();
    for target in [None, Some("remote")] {
        for suspend in [false, true] {
            let mut backend = RequestBackend::new(false, false);
            backend.target = target;
            backend.running_reads = if suspend { 2 } else { usize::MAX };
            backend.suspend_before_live_answer = suspend;
            let mut args = vec![
                "answer",
                "original",
                "--request-id",
                "question",
                "--input",
                answer.path().to_str().unwrap(),
            ];
            if let Some(target) = target {
                args.extend(["--target", target]);
            }
            let command = crate::native_v2_cli::parse_native_v2_args(
                args.into_iter().map(std::ffi::OsString::from),
            )
            .unwrap();
            let mut output = Vec::new();
            execute_native_v2_cli_with_context(
                command,
                &CliExecutionContext::new(&backend, &|_| None),
                &mut crate::native_v2_cli::NeverDetach,
                &mut output,
            )
            .await
            .unwrap();
            let calls = backend.resumes.lock().unwrap();
            assert!(calls[0].is_live_answer());
            assert!(calls[0].connections.is_empty());
            assert_eq!(calls.len(), if suspend { 2 } else { 1 });
            assert_eq!(calls.last().unwrap().is_live_answer(), !suspend);
            assert!(backend.rejected_answers.lock().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn only_an_unpinned_addressed_answer_follows_a_siblings_handoff() {
    let answer = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        answer.path(),
        r#"{"signals":{"decision":"approved"},"output":{}}"#,
    )
    .unwrap();
    // A head change can occur during ordinary preflight or while an inherited question's
    // successor is still preparing. The latter must use snapshot reads; run_watch panics here.
    for (pinned, preparing_reads) in [(true, 0), (false, 0), (true, 2), (false, 2)] {
        let mut backend = RequestBackend::new(false, false);
        backend.preparing_reads = preparing_reads;
        backend.running_reads = usize::MAX;
        backend.head_parts = ["original", "successor", "successor", "successor"]
            .map(RunId::new)
            .into();
        let mut args = vec![
            "answer",
            "original",
            "--target",
            "remote",
            "--request-id",
            "question",
            "--input",
            answer.path().to_str().unwrap(),
        ];
        if pinned {
            args.extend(["--part", "original"]);
        }
        let command = crate::native_v2_cli::parse_native_v2_args(
            args.into_iter().map(std::ffi::OsString::from),
        )
        .unwrap();
        let result = execute_native_v2_cli(
            command,
            &backend,
            &mut crate::native_v2_cli::NeverDetach,
            &mut Vec::new(),
        )
        .await;
        let calls = backend.resumes.lock().unwrap();
        if pinned {
            assert!(
                matches!(result, Err(NativeV2CliError::Remote { code,.. }) if code == openengine_cluster_protocol::RUN_CONFLICT)
            );
            assert!(calls.is_empty());
        } else {
            result.unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].part_id.as_str(), "successor");
            assert!(calls[0].is_live_answer());
        }
    }
}

#[tokio::test]
async fn inherited_answer_stops_when_the_preparing_controller_is_unavailable() {
    let mut backend = RequestBackend::new(false, false);
    backend.preparing_reads = usize::MAX;
    backend.unavailable_preparation = true;
    let command = crate::native_v2_cli::parse_native_v2_args(
        [
            "answer",
            "original",
            "--target",
            "remote",
            "--request-id",
            "question",
            "--input",
            "unreadable-answer-file",
        ]
        .into_iter()
        .map(std::ffi::OsString::from),
    )
    .expect("addressed answer");
    let result = execute_native_v2_cli(
        command,
        &backend,
        &mut crate::native_v2_cli::NeverDetach,
        &mut Vec::new(),
    )
    .await;
    assert!(
        result
            .expect_err("no controller")
            .to_string()
            .contains("request continuation is unavailable")
    );
    assert_eq!(backend.status_reads.lock().unwrap().len(), 1);
    assert!(backend.resumes.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_addressed_answer_preserves_its_files_when_preparation_exhausts_the_retry_window() {
    let mut backend = RequestBackend::new(false, false);
    backend.preparing_reads = usize::MAX;
    let answer = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(answer.path(), r#"{"signals":{},"output":{"file":{"kind":"staged","runId":"upload","operation":"answer"}}}"#).unwrap();
    let command = crate::native_v2_cli::parse_native_v2_args(
        [
            "answer",
            "original",
            "--request-id",
            "question",
            "--target",
            "remote",
            "--input",
            answer.path().to_str().unwrap(),
        ]
        .into_iter()
        .map(std::ffi::OsString::from),
    )
    .unwrap();
    let start = tokio::time::Instant::now();
    let error = execute_native_v2_cli(
        command,
        &backend,
        &mut crate::native_v2_cli::NeverDetach,
        &mut Vec::new(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, NativeV2CliError::Remote { code, .. } if code == "request_preparing"));
    assert!(start.elapsed() <= std::time::Duration::from_secs(30));
    assert!((2..40).contains(&backend.status_reads.lock().unwrap().len()));
    assert!(backend.resumes.lock().unwrap().is_empty());
    assert!(backend.rejected_answers.lock().unwrap().is_empty());
}

#[tokio::test]
async fn suspended_rewinds_keep_default_resume_and_ownership_guards() {
    let backend = RequestBackend::new(false, false);
    let request = backend
        .run_status(Some("remote"), RunStatusParams::new(RunId::new("original")))
        .await
        .unwrap();
    for wait in [false, true] {
        let mut status = request.clone();
        if wait {
            status.status =
                CliRunStatus::Target(crate::native_v2_cli::tests::support::future_wait_status());
        }
        for selection in [None, Some("--restart"), Some("--from-checkpoint")] {
            let mut args = vec!["resume", "original", "--target", "remote"];
            if let Some(flag) = selection {
                args.push(flag);
                if flag == "--from-checkpoint" {
                    args.push("entry");
                }
            }
            let NativeV2CliCommand::Resume(command) = crate::native_v2_cli::parse_native_v2_args(
                args.into_iter().map(std::ffi::OsString::from),
            )
            .unwrap() else {
                panic!("resume command")
            };
            let result = check_resume_status(&command, &status, false);
            if selection.is_none() {
                let error = result.unwrap_err().to_string();
                assert!(
                    error.contains(if wait {
                        "wait is due at"
                    } else {
                        "zeroshot answer"
                    }),
                    "{error}"
                );
            } else {
                result.unwrap();
                let mut claimed = status.clone();
                claimed.workspace_recovery.successor_run_id = Some(RunId::new("claimed"));
                assert!(check_resume_status(&command, &claimed, false).is_err());
                let mut stale = status.clone();
                stale.current_part_id = RunId::new("new-part");
                let mut pinned = command.clone();
                pinned.run.part_id = Some(RunId::new("original"));
                assert!(check_resume_status(&pinned, &stale, false).is_err());
            }
        }
    }
}
