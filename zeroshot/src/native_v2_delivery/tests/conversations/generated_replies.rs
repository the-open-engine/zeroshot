use super::*;
use crate::native_v2_runner::{
    AgentResponse, AgentResponseState, ProviderSchemaDialect, resolve_agent_response_with_dialect,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GeneratedReplies {
    MalformedThenEmpty,
    CiRepair,
    AlwaysMalformed,
    Empty,
    ForgedValid,
}

impl GeneratedReplies {
    pub(super) async fn run(
        self,
        lane: &ReviewedLane,
        invocation: &DriverInvocation,
        control: &DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let visit = lane.worker_visits.load(Ordering::SeqCst) - 1;
        assert!(visit == 0 || self == Self::CiRepair && visit == 1);
        if visit == 0 {
            assert!(
                invocation.node.input["codeFeedback"]
                    .as_str()
                    .unwrap()
                    .contains("internal feedback only")
            );
            assert_eq!(invocation.node.input["deliveryFeedback"], "");
        } else {
            assert_eq!(invocation.node.input["phase"]["after"], "ci_failed");
            assert!(
                invocation.node.input["deliveryFeedback"]
                    .as_str()
                    .unwrap()
                    .contains("reviewBaseRevision")
            );
        }
        let mut response = AgentResponseState::new(invocation.agent_prompt()?);
        let previous_calls = lane.model_calls.load(Ordering::SeqCst);
        loop {
            let turn = lane.model_calls.fetch_add(1, Ordering::SeqCst) - previous_calls;
            assert!(
                lane.reviewers
                    .iter()
                    .all(|reviewer| reviewer.load(Ordering::SeqCst) == visit)
            );
            assert_eq!(lane.forge.review_requests().is_empty(), visit == 0);
            if turn > 0 {
                assert!(response.prompt().contains("reviewResponses[0].version"));
                assert!(
                    response
                        .prompt()
                        .contains("64 ASCII hexadecimal characters")
                );
                assert!(response.prompt().contains("reviewResponses: []"));
                assert!(!response.prompt().contains("REJECTED_"));
            }
            let replies = match self {
                Self::Empty => json!([]),
                Self::MalformedThenEmpty | Self::CiRepair if turn > 0 || visit > 0 => {
                    json!([])
                }
                _ => json!([{"threadId":"REJECTED_INTERNAL_FEEDBACK",
                    "version":if self == Self::ForgedValid { "a".repeat(64) } else { "a".repeat(40) },
                    "disposition":"addressed","response":"REJECTED_REPLY"}]),
            };
            let reply = json!({"response":{"reviewResponses":replies,"reviewContext":format!("Prepared visit {visit}")}});
            let result = resolve_agent_response_with_dialect(
                &invocation.response,
                &reply.to_string(),
                ProviderSchemaDialect::OpenAiStrict,
                Some(invocation.response_context(&lane.workspace, control)),
            )?;
            if let Some(outcome) = response.accept("Fixture", control, result).await? {
                return Ok(outcome);
            }
        }
    }

    pub(super) fn assert_result(
        self,
        terminal: &TerminalResult,
        lane: &ReviewedLane,
        program: &std::path::Path,
    ) {
        let invalid = self == Self::AlwaysMalformed;
        assert_eq!(
            matches!(terminal, TerminalResult::Succeeded { .. }),
            !invalid,
            "{terminal:?}"
        );
        let visits = 1 + usize::from(self == Self::CiRepair);
        assert_eq!(lane.worker_visits.load(Ordering::SeqCst), visits);
        assert_eq!(
            lane.model_calls.load(Ordering::SeqCst),
            match self {
                Self::MalformedThenEmpty => 2,
                Self::AlwaysMalformed | Self::CiRepair => 3,
                _ => 1,
            }
        );
        for reviewer in &lane.reviewers {
            assert_eq!(
                reviewer.load(Ordering::SeqCst),
                if invalid { 0 } else { visits }
            );
        }
        let data = state(program);
        assert_eq!(data["threads"], json!([]));
        let calls = data["calls"].to_string();
        assert!(!calls.contains("resolveReviewThread"));
        assert!(!calls.contains("REJECTED_REPLY"));
        if invalid {
            assert!(!lane.forge.pushed.load(Ordering::SeqCst));
            assert!(lane.forge.review_requests().is_empty());
        }
        if invalid {
            assert_eq!(lane.forge.merge_requests.load(Ordering::SeqCst), 0);
        }
    }
}

pub(super) async fn accept_worker_output(
    lane: &ReviewedLane,
    invocation: &DriverInvocation,
    control: &DriverControl,
    output: Value,
) -> Result<WorkerOutcome, NodeRunnerError> {
    lane.model_calls.fetch_add(1, Ordering::SeqCst);
    let result = resolve_agent_response_with_dialect(
        &invocation.response,
        &json!({"response":output}).to_string(),
        ProviderSchemaDialect::OpenAiStrict,
        Some(invocation.response_context(&lane.workspace, control)),
    )?;
    assert!(
        matches!(result, AgentResponse::Complete(_)),
        "valid replies need no correction"
    );
    AgentResponseState::new(invocation.agent_prompt()?)
        .accept("Fixture", control, result)
        .await?
        .ok_or(NodeRunnerError::Driver)
}

#[tokio::test]
async fn generated_review_responses_correct_before_both_reviewers_and_preserve_delivery_gates() {
    for delivery_mode in [TemplateDelivery::PullRequest, TemplateDelivery::Merge] {
        for import_depth in 0..=2 {
            for generated in [
                GeneratedReplies::MalformedThenEmpty,
                GeneratedReplies::CiRepair,
                GeneratedReplies::AlwaysMalformed,
                GeneratedReplies::Empty,
                GeneratedReplies::ForgedValid,
            ] {
                run_conversation_case(ConversationCase {
                    kind: "Bot",
                    respond: false,
                    race: None,
                    delivery_mode,
                    generated: Some(generated),
                    import_depth,
                    feedback_case: None,
                })
                .await;
            }
        }
    }
}

pub(super) fn advance_target(repo: &TempRepo) {
    use crate::native_v2_candidate::test_support::{commit_all, path_text};
    let upstream = repo.root.child("upstream");
    git(
        repo.root.path(),
        &["clone", path_text(&repo.remote), path_text(&upstream)],
    );
    fs::write(upstream.join("upstream.txt"), "target work to preserve\n").unwrap();
    commit_all(&upstream, "advance target before delivery");
    git(&upstream, &["push", "origin", "main"]);
}
