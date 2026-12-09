//! Evidence for build and external-status policies is bound to the captured PR iteration.
use super::{
    Api, ApiRequest, Evaluation, PullRequest, SourceChecks, SourceDeliveryCredential,
    SourceDeliveryError, Value, BUILD,
};
use crate::source_code_provider::adapters::core::ci_diagnostics::{
    JobLog, bounded_text, include_job_logs, job_log_tail, redact_log, MAX_FAILED_CHECK_LOGS,
    MAX_FAILURE_DIAGNOSTIC_CHARS, MAX_FAILURE_ITEM_CHARS,
};

pub(super) async fn check(
    api: &Api,
    pr: &PullRequest,
    e: &Evaluation,
    cred: SourceDeliveryCredential<'_>,
) -> Result<SourceChecks, SourceDeliveryError> {
    if !matches!(e.status.as_str(), "approved" | "rejected") {
        return Ok(SourceChecks::Pending);
    }
    if e.configuration.kind.id == BUILD {
        build(api, pr, e, cred).await
    } else {
        status(api, pr, e, cred).await
    }
}

fn same_revision(actual: &Value, expected: &Option<super::super::review::Commit>) -> bool {
    expected
        .as_ref()
        .is_some_and(|commit| actual.as_str() == Some(&commit.commit_id))
}

fn current_build_id(context: &Value, pr: &PullRequest) -> Option<u64> {
    let current = same_revision(
        &context["lastMergeSourceCommitId"],
        &pr.last_merge_source_commit,
    ) && same_revision(
        &context["lastMergeTargetCommitId"],
        &pr.last_merge_target_commit,
    ) && same_revision(&context["lastMergeCommitId"], &pr.last_merge_commit)
        && context["isExpired"] == false
        && context["buildIsNotCurrent"] == false;
    context["buildId"].as_u64().filter(|id| current && *id > 0)
}

async fn build(
    api: &Api,
    pr: &PullRequest,
    e: &Evaluation,
    cred: SourceDeliveryCredential<'_>,
) -> Result<SourceChecks, SourceDeliveryError> {
    let c = &e.context;
    let Some(id) = current_build_id(c, pr) else {
        return Ok(SourceChecks::Pending);
    };
    let project = pr.repository.project.id.as_str();
    let number = id.to_string();
    let build: Value = api
        .json(
            ApiRequest::get(&[project, "_apis", "build", "builds", &number]),
            cred,
        )
        .await?;
    if !matches_build(&build, e, pr, id) {
        return Ok(SourceChecks::Pending);
    }
    match (e.status.as_str(), build["result"].as_str()) {
        ("approved", Some("succeeded" | "partiallySucceeded")) => Ok(SourceChecks::Passed),
        ("rejected", Some("failed" | "canceled" | "partiallySucceeded")) => {
            Ok(SourceChecks::Failed {
                diagnostic: failure(api, project, &number, cred).await,
            })
        }
        _ => Ok(SourceChecks::Pending),
    }
}

fn matches_build(build: &Value, evaluation: &Evaluation, pr: &PullRequest, id: u64) -> bool {
    build["id"] == id
        && build["repository"]["id"] == pr.repository.id.as_str()
        && build["definition"]["id"].as_u64().is_some()
        && build["definition"]["id"] == evaluation.configuration.settings["buildDefinitionId"]
        && build["sourceBranch"] == format!("refs/pull/{}/merge", pr.pull_request_id)
        && build["sourceVersion"] == evaluation.context["lastMergeCommitId"]
        && build["status"] == "completed"
}

async fn failure(
    api: &Api,
    project: &str,
    build: &str,
    cred: SourceDeliveryCredential<'_>,
) -> String {
    let summary = format!("Required Azure Pipelines build {build} failed");
    let timeline: Result<Value, _> = api
        .json(
            ApiRequest::get(&[project, "_apis", "build", "builds", build, "timeline"]),
            cred,
        )
        .await;
    let Ok(timeline) = timeline else {
        return format!("{summary} (timeline unavailable)");
    };
    let Some(records) = timeline["records"].as_array() else {
        return summary;
    };
    let mut summary = vec![summary];
    let mut ids = std::collections::BTreeSet::new();
    for record in records.iter().filter(|r| {
        matches!(
            r["result"].as_str(),
            Some("failed" | "canceled" | "succeededWithIssues")
        )
    }) {
        if let Some(name) = record["name"].as_str() {
            summary.push(name.to_owned());
        }
        if let Some(issues) = record["issues"].as_array() {
            summary.extend(
                issues
                    .iter()
                    .filter_map(|i| i["message"].as_str().map(str::to_owned)),
            );
        }
        if let Some(id) = record["log"]["id"].as_u64().filter(|id| *id > 0) {
            ids.insert(id);
        }
    }
    let secrets = api.network_secrets();
    let mut diagnostic = bounded_text(
        &redact_log(&summary.join("\n"), cred, &secrets),
        MAX_FAILURE_DIAGNOSTIC_CHARS,
    );
    let mut logs = Vec::new();
    for id in ids.into_iter().take(MAX_FAILED_CHECK_LOGS) {
        let path = [
            project,
            "_apis",
            "build",
            "builds",
            build,
            "logs",
            &id.to_string(),
        ];
        let log = match api.bytes(ApiRequest::get(&path), cred).await {
            Ok(body) => {
                let text = String::from_utf8_lossy(&body);
                job_log_tail(&text, text.len(), cred, &secrets)
            }
            Err(error) => JobLog::unavailable(format!("Azure build log unavailable: {error}")),
        };
        logs.push((id, log));
    }
    include_job_logs(&mut diagnostic, "Azure Pipelines", &logs);
    diagnostic
}

async fn status(
    api: &Api,
    pr: &PullRequest,
    e: &Evaluation,
    cred: SourceDeliveryCredential<'_>,
) -> Result<SourceChecks, SourceDeliveryError> {
    let Some(id) = e.context["latestStatusId"].as_u64().filter(|i| *i > 0) else {
        return Ok(SourceChecks::Pending);
    };
    let project = &pr.repository.project.id;
    let repo = &pr.repository.id;
    let number = pr.pull_request_id.to_string();
    let id_text = id.to_string();
    let status: Value = api
        .json(
            ApiRequest::get(&[
                project,
                "_apis",
                "git",
                "repositories",
                repo,
                "pullRequests",
                &number,
                "statuses",
                &id_text,
            ]),
            cred,
        )
        .await?;
    let iterations: super::List<Value> = api
        .json(
            ApiRequest::get(&[
                project,
                "_apis",
                "git",
                "repositories",
                repo,
                "pullRequests",
                &number,
                "iterations",
            ]),
            cred,
        )
        .await?;
    if !matches_status(&status, e, id) || !current_iteration(&status, &iterations.value, pr) {
        return Ok(SourceChecks::Pending);
    }
    match (e.status.as_str(), status["state"].as_str()) {
        ("approved", Some("succeeded")) => Ok(SourceChecks::Passed),
        ("rejected", Some("failed" | "error")) => {
            let detail = format!(
                "Required Azure status {} failed: {}",
                status["context"]["name"].as_str().unwrap_or_default(),
                status["description"].as_str().unwrap_or_default()
            );
            Ok(SourceChecks::Failed {
                diagnostic: bounded_text(
                    &redact_log(&detail, cred, &api.network_secrets()),
                    MAX_FAILURE_ITEM_CHARS,
                ),
            })
        }
        _ => Ok(SourceChecks::Pending),
    }
}
fn current_iteration(status: &Value, iterations: &[Value], pr: &PullRequest) -> bool {
    let Some(iter) = iterations.iter().max_by_key(|i| i["id"].as_u64()) else {
        return false;
    };
    status["iterationId"].as_u64().is_some()
        && status["iterationId"] == iter["id"]
        && same_revision(
            &iter["sourceRefCommit"]["commitId"],
            &pr.last_merge_source_commit,
        )
        && same_revision(
            &iter["targetRefCommit"]["commitId"],
            &pr.last_merge_target_commit,
        )
}

fn matches_status(status: &Value, e: &Evaluation, id: u64) -> bool {
    let config = &e.configuration.settings;
    status["id"] == id
        && status["context"]["name"].as_str().is_some()
        && status["context"]["name"] == config["statusName"]
        && status["context"]["genre"].as_str().unwrap_or_default()
            == config["statusGenre"].as_str().unwrap_or_default()
        && (config["authorId"].is_null() || status["createdBy"]["id"] == config["authorId"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn required_evidence_tracks_both_git_refs_and_the_newest_iteration() {
        let mut pr: PullRequest = serde_json::from_value(json!({
            "repository": {"id":"repo", "name":"repo", "webUrl":"https://dev.azure.com/o/p/_git/r", "project":{"id":"p","name":"p"}},
            "pullRequestId": 7, "title": "change", "status": "active", "isDraft": false,
            "sourceRefName":"refs/heads/topic", "targetRefName":"refs/heads/main",
            "lastMergeSourceCommit":{"commitId":"source"}, "lastMergeTargetCommit":{"commitId":"base"}, "lastMergeCommit":{"commitId":"merge"}
        })).unwrap();
        let mut context = json!({"buildId":42,"isExpired":false,"buildIsNotCurrent":false,
            "lastMergeSourceCommitId":"source","lastMergeTargetCommitId":"base","lastMergeCommitId":"merge"});
        let iterations = [
            json!({"id":3,"sourceRefCommit":{"commitId":"source"},"targetRefCommit":{"commitId":"base"}}),
            json!({"id":2}),
        ];
        let status = json!({"iterationId":3});
        assert_eq!(current_build_id(&context, &pr), Some(42));
        assert!(current_iteration(&status, &iterations, &pr));
        assert!(!current_iteration(&json!({}), &iterations, &pr));
        assert!(!current_iteration(
            &json!({"iterationId":2}),
            &iterations,
            &pr
        ));
        context["isExpired"] = json!(true);
        assert_eq!(current_build_id(&context, &pr), None);
        context["isExpired"] = json!(false);
        pr.last_merge_target_commit.as_mut().unwrap().commit_id = "new-base".into();
        assert_eq!(current_build_id(&context, &pr), None);
        assert!(!current_iteration(&status, &iterations, &pr));
    }
}
