use super::*;
use crate::v2_run_ledger::NodeSnapshot;
use crate::native_v2_contract::ExecutionId;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FeedbackCase {
    BotStandalone,
    HumanStandalone,
    UnprivilegedUser,
    BotInline,
    BotChangeRequest,
    BotUnresolved,
}

pub(super) struct FeedbackRun<'a> {
    pub(super) terminal: &'a TerminalResult,
    pub(super) lane: &'a ReviewedLane,
    pub(super) program: &'a Path,
    pub(super) mode: TemplateDelivery,
}

impl FeedbackCase {
    pub(super) fn prepare(self, program: &Path) {
        let mut data = state(program);
        let mut comment = data["threads"][0]["comments"][0].clone();
        data["issue_comment"] = comment.clone();
        data["issue_comment"]["id"] = json!(50);
        if matches!(self, Self::HumanStandalone | Self::UnprivilegedUser) {
            data["issue_comment"]["user"]["type"] = json!("User");
            // Login spelling cannot substitute for GitHub's actor type.
            data["issue_comment"]["user"]["login"] = json!("reviewer[bot]");
        }
        if self == Self::HumanStandalone {
            data["permission"] = json!("write");
        }
        if self == Self::BotInline {
            comment["line"] = json!(7);
            data["inline_comments"] = json!([comment]);
        }
        if self == Self::BotChangeRequest {
            data["reviews"] = json!([{
                "id":60,"state":"CHANGES_REQUESTED","submitted_at":"one",
                "commit_id":comment["commit_id"],"user":comment["user"],"body":""
            }]);
        }
        if self != Self::BotUnresolved {
            data["threads"] = json!([]);
        }
        save(program, &data);
    }

    fn repairs(self) -> usize {
        match self {
            Self::BotStandalone | Self::UnprivilegedUser => 0,
            Self::HumanStandalone => 2,
            Self::BotInline | Self::BotChangeRequest | Self::BotUnresolved => 1,
        }
    }

    pub(super) fn assert_result(self, run: FeedbackRun<'_>) {
        let FeedbackRun {
            terminal,
            lane,
            program,
            mode,
        } = run;
        let succeeds = self != Self::BotUnresolved;
        assert_eq!(
            matches!(terminal, TerminalResult::Succeeded { .. }),
            succeeds,
            "{self:?}: {terminal:?}"
        );
        assert_eq!(
            lane.worker_visits.load(Ordering::SeqCst),
            1 + self.repairs()
        );
        for reviewer in &lane.reviewers {
            assert_eq!(reviewer.load(Ordering::SeqCst), 1 + self.repairs());
        }
        assert_eq!(lane.model_calls.load(Ordering::SeqCst), 1 + self.repairs());
        assert_eq!(
            lane.forge.merge_requests.load(Ordering::SeqCst),
            usize::from(succeeds && mode == TemplateDelivery::Merge)
        );
        if let TerminalResult::Succeeded { output } = terminal {
            assert_eq!(
                output["version"],
                if mode == TemplateDelivery::Merge {
                    "v3"
                } else {
                    "v2"
                }
            );
            assert_eq!(
                output["outcome"],
                if mode == TemplateDelivery::Merge {
                    "merged"
                } else {
                    "ready"
                }
            );
        }
        let data = state(program);
        let versions = data["issue_versions"].as_array().unwrap();
        assert_eq!(versions[0], "one");
        assert_eq!(versions[1], "two");
        if succeeds {
            assert!(
                versions.len() >= 3,
                "new, edited and repeated comments must all be read"
            );
            assert_eq!(versions[2], "two");
        } else {
            assert_eq!(data["threads"][0]["resolved"], false);
            assert!(
                format!("{terminal:?}").contains("previously forwarded feedback is not resolution")
            );
        }
        let calls = data["calls"].to_string();
        assert!(!calls.contains("resolveReviewThread"));
        assert!(!calls.contains("addPullRequestReviewThreadReply"));
    }

    pub(super) fn assert_executions(self, executions: &BTreeMap<ExecutionId, NodeSnapshot>) {
        for node in ["worker", "acceptance", "code", "deliver"] {
            assert_eq!(
                executions
                    .values()
                    .filter(|execution| execution.reference.node.as_str() == node)
                    .count(),
                1 + self.repairs(),
                "{self:?}: {node}"
            );
        }
        let repairs = executions
            .values()
            .filter(|execution| {
                execution.reference.node.as_str() == "worker"
                    && execution.input["phase"]["after"] == "repair_required"
            })
            .collect::<Vec<_>>();
        assert_eq!(repairs.len(), self.repairs());
        let expected_id = match self {
            Self::HumanStandalone => "issue_comment:50",
            Self::BotInline => "review_comment:41",
            Self::BotChangeRequest => "review:60",
            _ => "THREAD_1",
        };
        let mut versions = std::collections::BTreeSet::new();
        for repair in repairs {
            let feedback = repair.input["deliveryFeedback"].as_str().unwrap();
            assert!(feedback.contains(expected_id));
            if self != Self::HumanStandalone {
                assert!(!feedback.contains("issue_comment:50"));
            }
            let item: Value = serde_json::from_str(
                feedback
                    .split("--- feedback item ---")
                    .nth(1)
                    .unwrap()
                    .trim(),
            )
            .unwrap();
            assert!(
                versions.insert(item["version"].as_str().unwrap().to_owned()),
                "each feedback version repairs only once"
            );
        }
    }
}

async fn run_feedback_cases(cases: &[FeedbackCase]) {
    for delivery_mode in [TemplateDelivery::PullRequest, TemplateDelivery::Merge] {
        for case in cases {
            run_conversation_case(ConversationCase {
                kind: "Bot",
                respond: false,
                race: None,
                delivery_mode,
                generated: None,
                import_depth: 0,
                feedback_case: Some(*case),
            })
            .await;
        }
    }
}

#[tokio::test]
async fn standalone_bot_comments_edits_and_repeats_never_repair_or_repeat_reviewers() {
    run_feedback_cases(&[FeedbackCase::BotStandalone]).await;
}

#[tokio::test]
async fn authorized_human_comments_and_edits_each_repair_once_but_user_apps_need_write_access() {
    run_feedback_cases(&[
        FeedbackCase::HumanStandalone,
        FeedbackCase::UnprivilegedUser,
    ])
    .await;
}

#[tokio::test]
async fn bot_inline_findings_change_requests_and_unresolved_threads_survive_standalone_summaries() {
    run_feedback_cases(&[
        FeedbackCase::BotInline,
        FeedbackCase::BotChangeRequest,
        FeedbackCase::BotUnresolved,
    ])
    .await;
}
