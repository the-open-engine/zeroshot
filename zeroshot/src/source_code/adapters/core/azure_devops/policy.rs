//! Policies scoped by Azure to this repository and target ref. An evaluation can lag its
//! configuration or the current PR iteration; an absent evaluation never clears a required gate.
use std::collections::BTreeMap;
use serde::Deserialize;
use serde_json::Value;
use super::{Api, ApiRequest, List, review::PullRequest};
use crate::source_code_provider::{SourceChecks, SourceDeliveryCredential, SourceDeliveryError};

#[path = "policy_ci.rs"]
mod ci;
const BUILD: &str = "0609b952-1397-4640-95ec-e00a01b2c241";
const STATUS: &str = "cbdc66da-9728-4af8-aada-9a5a32e4a226";
const STRATEGY: &str = "fa4e907d-c16b-4a4c-9dfa-4916e5d171ab";
const MIN_REVIEWERS: &str = "fa4e907d-c16b-4a4c-9dfa-4906e5d171dd";
const REQUIRED_REVIEWERS: &str = "fd2167ab-b0be-447a-8ec8-39368250530e";

#[derive(Deserialize)]
struct PolicyType {
    id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Configuration {
    id: u64,
    revision: u64,
    is_enabled: bool,
    is_blocking: bool,
    #[serde(rename = "type")]
    kind: PolicyType,
    settings: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Evaluation {
    artifact_id: String,
    configuration: Configuration,
    status: String,
    #[serde(default)]
    context: Value,
}

impl Evaluation {
    fn missing_configuration(&self, configs: &[Configuration]) -> bool {
        self.status != "notApplicable"
            && self.configuration.is_enabled
            && self.configuration.is_blocking
            && !configs.iter().any(|c| c.id == self.configuration.id)
    }
}

impl Configuration {
    fn evaluation<'a>(&self, evaluations: &'a BTreeMap<u64, Evaluation>) -> Option<&'a Evaluation> {
        evaluations.get(&self.id).filter(|e| {
            e.configuration.revision == self.revision && e.configuration.kind.id == self.kind.id
        })
    }
}

pub(super) struct Assessment {
    pub(super) checks: SourceChecks,
    pub(super) ready: bool,
    pub(super) human_gate: bool,
    pub(super) strategy: &'static str,
}

// The branch-filtered configuration API also returns repository settings and push restrictions.
// Azure enforces these on Git writes and never creates a PR evaluation for them.
fn repository_policy(kind: &str) -> bool {
    matches!(
        kind,
        "2e26e725-8201-4edd-8bf5-978563c34a80" // file size
        | "51c78909-e838-41a2-9496-c647091e3c61" // file name
        | "001a79cf-fda1-4c4e-9e7c-bac40ee5ead8" // path length
        | "db2b9b4c-180d-4529-9701-01541d19f36b" // reserved names
        | "77ed4bd3-b063-4689-934a-175e4d0a78d7" // author email
        | "ec003f37-8db0-4e10-992a-a2895045752c" | "90f9629b-664b-4804-a560-dd79b0c628f8" // secrets scanning
        | "0517f88d-4ec5-4343-9d26-9930ebd53069" | "7ed39669-655c-494e-b4a0-a08b4da0fcce" // repository settings
    )
}

impl Assessment {
    fn new(
        pr: &PullRequest,
        configs: &[Configuration],
        evaluations: &BTreeMap<u64, Evaluation>,
    ) -> Result<Self, SourceDeliveryError> {
        let blocked = pr.is_draft
            || evaluations
                .values()
                .any(|e| e.missing_configuration(configs));
        Ok(Self {
            checks: if blocked {
                SourceChecks::Pending
            } else {
                SourceChecks::NotRequired
            },
            ready: !blocked,
            human_gate: !blocked,
            strategy: merge_strategy(configs, &pr.completion_options)?,
        })
    }
    fn pending(&mut self) {
        self.ready = false;
        self.human_gate = false;
        if !matches!(self.checks, SourceChecks::Failed { .. }) {
            self.checks = SourceChecks::Pending;
        }
    }
    fn record_policy(&mut self, kind: &str, status: &str) {
        match (kind, status) {
            // Completion carries an allowed strategy explicitly. Azure reevaluates it on write.
            (_, "approved") | (STRATEGY, "rejected") => (),
            (MIN_REVIEWERS | REQUIRED_REVIEWERS, "queued" | "running" | "rejected") => {
                self.ready = false
            }
            _ => self.pending(),
        }
    }
    fn record_check(&mut self, check: SourceChecks) {
        if matches!(check, SourceChecks::Failed { .. } | SourceChecks::Pending) {
            self.pending();
        }
        // Failure evidence outranks waiting on another policy, and pending outranks passed.
        match (&self.checks, &check) {
            (SourceChecks::Failed { .. }, _) | (SourceChecks::Pending, SourceChecks::Passed) => (),
            _ => self.checks = check,
        }
    }
}

pub(super) async fn assess(
    api: &Api,
    pr: &PullRequest,
    cred: SourceDeliveryCredential<'_>,
) -> Result<Assessment, SourceDeliveryError> {
    let configs = configurations(api, pr, cred).await?;
    let artifact = format!(
        "vstfs:///CodeReview/CodeReviewId/{}/{}",
        pr.repository.project.id, pr.pull_request_id
    );
    let evaluations = evaluations(api, &pr.repository.project.id, &artifact, cred).await?;
    let configs: Vec<_> = configs
        .into_iter()
        .filter(|c| {
            c.evaluation(&evaluations)
                .is_none_or(|e| e.status != "notApplicable")
        })
        .collect();
    let mut result = Assessment::new(pr, &configs, &evaluations)?;
    for config in &configs {
        match config.evaluation(&evaluations) {
            Some(e) if matches!(config.kind.id.as_str(), BUILD | STATUS) => {
                result.record_check(ci::check(api, pr, e, cred).await?);
            }
            Some(e) => result.record_policy(&config.kind.id, &e.status),
            None => result.pending(),
        }
    }
    result.human_gate &= !result.ready;
    Ok(result)
}

fn merge_strategy(
    configs: &[Configuration],
    options: &Value,
) -> Result<&'static str, SourceDeliveryError> {
    let strategies = [
        ("noFastForward", "allowNoFastForward"),
        ("squash", "allowSquash"),
        ("rebase", "allowRebase"),
        ("rebaseMerge", "allowRebaseMerge"),
    ];
    let allowed: Vec<_> = strategies
        .iter()
        .filter(|(_, key)| {
            configs
                .iter()
                .filter(|c| c.kind.id == STRATEGY)
                .all(|c| c.settings[*key] == true)
        })
        .map(|(name, _)| *name)
        .collect();
    allowed
        .iter()
        .copied()
        .find(|s| options["mergeStrategy"].as_str() == Some(*s))
        .or_else(|| allowed.first().copied())
        .ok_or_else(|| {
            SourceDeliveryError::api(
                None,
                "Azure target policies allow no common PR merge strategy",
            )
        })
}

async fn configurations(
    api: &Api,
    pr: &PullRequest,
    cred: SourceDeliveryCredential<'_>,
) -> Result<Vec<Configuration>, SourceDeliveryError> {
    let path = [
        pr.repository.project.id.as_str(),
        "_apis",
        "git",
        "policy",
        "configurations",
    ];
    let mut found = Vec::new();
    let mut cursor = None;
    for _ in 0..32 {
        let mut req = ApiRequest::get(&path)
            .query("repositoryId", pr.repository.id.clone())
            .query("refName", pr.target_ref_name.clone())
            .query("$top", "100");
        if let Some(token) = cursor {
            req = req.query("continuationToken", token);
        }
        let (page, next): (List<Configuration>, _) = api.page(req, cred).await?;
        found.extend(
            page.value
                .into_iter()
                .filter(|c| c.is_enabled && c.is_blocking && !repository_policy(&c.kind.id)),
        );
        if next.is_none() {
            return Ok(found);
        }
        cursor = next;
    }
    Err(SourceDeliveryError::api(
        None,
        "Azure policy configuration list exceeded its bound",
    ))
}
async fn evaluations(
    api: &Api,
    project: &str,
    artifact: &str,
    cred: SourceDeliveryCredential<'_>,
) -> Result<BTreeMap<u64, Evaluation>, SourceDeliveryError> {
    let mut found = BTreeMap::new();
    for page in 0..32 {
        let page: List<Evaluation> = api
            .json(
                ApiRequest::get(&[project, "_apis", "policy", "evaluations"])
                    .version("7.1-preview.1")
                    .query("artifactId", artifact)
                    .query("includeNotApplicable", "true")
                    .query("$top", "100")
                    .query("$skip", (100 * page).to_string()),
                cred,
            )
            .await?;
        let count = page.value.len();
        for e in page.value {
            let resource = percent_encoding::percent_decode_str(&e.artifact_id)
                .decode_utf8()
                .map_err(|_| SourceDeliveryError::Rejected)?;
            if resource != artifact || found.insert(e.configuration.id, e).is_some() {
                return Err(SourceDeliveryError::identity(
                    "Azure policy evaluation changed or duplicated its identity",
                ));
            }
        }
        if count < 100 {
            return Ok(found);
        }
    }
    Err(SourceDeliveryError::api(
        None,
        "Azure policy evaluation list exceeded its bound",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn restriction(settings: Value) -> Configuration {
        Configuration {
            id: 1,
            revision: 1,
            is_enabled: true,
            is_blocking: true,
            kind: PolicyType {
                id: STRATEGY.into(),
            },
            settings,
        }
    }

    #[test]
    fn push_restrictions_do_not_require_a_pr_evaluation() {
        assert!(repository_policy("2e26e725-8201-4edd-8bf5-978563c34a80"));
        assert!(!repository_policy(BUILD));
        assert!(!repository_policy("future-branch-policy"));
    }

    #[test]
    fn chooses_a_strategy_allowed_by_every_blocking_configuration() {
        let one = restriction(json!({"allowSquash":true,"allowRebase":true}));
        let two = restriction(json!({"allowSquash":true}));
        assert_eq!(
            merge_strategy(&[one, two], &json!({"mergeStrategy":"rebase"})).ok(),
            Some("squash")
        );
        assert!(
            merge_strategy(
                &[
                    restriction(json!({"allowRebase":true})),
                    restriction(json!({"allowSquash":true}))
                ],
                &Value::Null
            )
            .is_err()
        );
        assert_eq!(
            merge_strategy(&[], &json!({"mergeStrategy":"rebaseMerge"})).ok(),
            Some("rebaseMerge")
        );
    }

    #[test]
    fn failed_check_stays_visible_while_other_checks_change() {
        let mut result = Assessment {
            checks: SourceChecks::NotRequired,
            ready: true,
            human_gate: true,
            strategy: "squash",
        };
        result.record_check(SourceChecks::Pending);
        result.record_check(SourceChecks::Passed);
        assert_eq!(result.checks, SourceChecks::Pending);
        result.record_check(SourceChecks::Failed {
            diagnostic: "build 12".into(),
        });
        result.record_check(SourceChecks::Pending);
        assert!(matches!(result.checks, SourceChecks::Failed { .. }));
        assert!(!result.ready && !result.human_gate);
    }
}
