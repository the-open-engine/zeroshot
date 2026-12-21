use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use super::*;
use crate::source_code_provider::adapters::{issues, review_body};

#[derive(Deserialize)]
pub(super) struct Project {
    pub(super) visibility: Option<String>,
    pub(super) id: String,
    pub(super) name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Repository {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) project: Project,
    web_url: String,
    #[serde(default)]
    is_disabled: bool,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Commit {
    pub(super) commit_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PullRequest {
    pub(super) repository: Repository,
    pub(super) pull_request_id: u64,
    pub(super) source_ref_name: String,
    pub(super) target_ref_name: String,
    pub(super) last_merge_source_commit: Option<Commit>,
    pub(super) last_merge_target_commit: Option<Commit>,
    pub(super) last_merge_commit: Option<Commit>,
    pub(super) is_draft: bool,
    #[serde(default)]
    pub(super) completion_options: Value,
    status: String,
    // Azure omits this for an abandoned PR, and while newly created PRs are awaiting a test merge.
    #[serde(default)]
    merge_status: String,
    completion_queue_time: Option<String>,
    pub(super) fork_source: Option<Value>,
    auto_complete_set_by: Option<Value>,
    title: String,
    #[serde(default)]
    description: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GitRef {
    name: String,
    object_id: String,
}

pub(super) fn split(repository: &str) -> Result<(&str, &str), SourceDeliveryError> {
    repository
        .split_once('/')
        .filter(|(p, r)| !p.is_empty() && !r.is_empty() && !r.contains('/'))
        .ok_or_else(|| {
            SourceDeliveryError::identity(
                "Azure repository must identify one project and repository",
            )
        })
}
pub(super) fn id(value: &str) -> Result<u64, SourceDeliveryError> {
    super::super::positive_id(value).ok_or(SourceDeliveryError::Rejected)
}
fn ref_name(branch: &str) -> String {
    format!("refs/heads/{branch}")
}
fn checked_description(body: String) -> Result<String, SourceDeliveryError> {
    if body.encode_utf16().count() > 4000 {
        return Err(SourceDeliveryError::identity(
            "Azure pull request description exceeds 4,000 characters including preserved text and delivery metadata",
        ));
    }
    Ok(body)
}
fn mismatch() -> SourceDeliveryError {
    SourceDeliveryError::identity(
        "Azure pull request changed repository, review ID, source, or target",
    )
}
fn syncing() -> SourceDeliveryError {
    SourceDeliveryError::api(
        None,
        "Azure pull request and published Git refs have not synchronized",
    )
    .temporary()
}
fn revision(commit: &Option<Commit>) -> Result<&str, SourceDeliveryError> {
    commit
        .as_ref()
        .map(|c| c.commit_id.as_str())
        .filter(|v| valid_git_revision(v))
        .ok_or_else(syncing)
}
fn azure_name(admitted: &str, name: &str, guid: &str) -> bool {
    uuid::Uuid::parse_str(guid).is_ok_and(|id| !id.is_nil())
        && (admitted.eq_ignore_ascii_case(name) || admitted.eq_ignore_ascii_case(guid))
}

impl Repository {
    pub(super) fn require(
        &self,
        base: &SourceForgeBaseUrl,
        identity: &str,
    ) -> Result<(), SourceDeliveryError> {
        let (org, web_path) = urls::repo_reference(&self.web_url).ok_or_else(mismatch)?;
        let (web_project, web_repo) = split(&web_path)?;
        let (project, repo) = split(identity)?;
        if self.is_disabled
            || org != *base
            || !web_project.eq_ignore_ascii_case(&self.project.name)
            || !web_repo.eq_ignore_ascii_case(&self.name)
            || !azure_name(project, &self.project.name, &self.project.id)
            || !azure_name(repo, &self.name, &self.id)
        {
            return Err(mismatch());
        }
        Ok(())
    }
}
impl PullRequest {
    fn require(
        &self,
        authority: &AzureDevOpsAuthority,
        receipt: &SourceReviewReceipt,
    ) -> Result<(), SourceDeliveryError> {
        self.repository
            .require(&authority.base_url, &receipt.repository)?;
        if self.pull_request_id != id(&receipt.review_id)?
            || self.fork_source.is_some()
            || self.source_ref_name != ref_name(&receipt.head_branch)
            || self.target_ref_name != ref_name(&receipt.target_branch)
        {
            return Err(mismatch());
        }
        Ok(())
    }
    fn require_metadata(&self, title: &str, description: &str) -> Result<(), SourceDeliveryError> {
        if self.status == "active" && self.title == title && self.description == description {
            Ok(())
        } else {
            Err(SourceDeliveryError::identity(
                "Azure pull request metadata differs from the requested update",
            ))
        }
    }
    fn merge_blocker(&self) -> Result<Option<SourceMergeRequestOutcome>, SourceDeliveryError> {
        if self.merge_candidate() {
            if self.auto_complete_set_by.is_some() {
                return Err(SourceDeliveryError::identity(
                    "Azure pull request already has an independent auto-completion request",
                ));
            }
            return Ok(None);
        }
        Ok(Some(match self.merge_status.as_str() {
            "conflicts" => SourceMergeRequestOutcome::Conflict,
            _ => SourceMergeRequestOutcome::Pending,
        }))
    }
    fn still_mergeable(&self, approved: &Self) -> Result<bool, SourceDeliveryError> {
        Ok(self.merge_blocker()?.is_none()
            && self.last_merge_target_commit == approved.last_merge_target_commit)
    }
    fn merge_candidate(&self) -> bool {
        self.status == "active"
            && !self.is_draft
            && self.merge_status == "succeeded"
            && self.completion_queue_time.is_none()
    }
    fn require_head(&self, receipt: &SourceReviewReceipt) -> Result<(), SourceDeliveryError> {
        if revision(&self.last_merge_source_commit)? != receipt.head_revision {
            return Err(SourceDeliveryError::identity(
                "Azure pull request head differs from the reviewed revision",
            ));
        }
        Ok(())
    }
    fn terminal(&self) -> Result<Option<SourceReviewState>, SourceDeliveryError> {
        match self.status.as_str() {
            "active" => Ok(None),
            "abandoned" => Ok(Some(SourceReviewState::Closed)),
            "completed" => Ok(Some(SourceReviewState::Merged {
                merge_revision: revision(&self.last_merge_commit)?.to_owned(),
            })),
            _ => Err(SourceDeliveryError::identity(
                "Azure returned an unknown pull request state",
            )),
        }
    }
    fn artifact(&self) -> String {
        format!(
            "vstfs:///Git/PullRequestId/{}%2f{}%2f{}",
            self.repository.project.id, self.repository.id, self.pull_request_id
        )
    }
}

impl AzureDevOpsAuthority {
    pub(super) async fn repository(
        &self,
        repository: &str,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Repository, SourceDeliveryError> {
        let (p, r) = split(repository)?;
        let value: Repository = self
            .api
            .json(
                ApiRequest::get(&[p, "_apis", "git", "repositories", r]),
                cred,
            )
            .await?;
        value.require(&self.base_url, repository)?;
        Ok(value)
    }
    pub(super) async fn branch_revision(
        &self,
        repository: &str,
        branch: &str,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Option<String>, SourceDeliveryError> {
        let (p, r) = split(repository)?;
        let name = ref_name(branch);
        let path = [p, "_apis", "git", "repositories", r, "refs"];
        let mut next = None::<String>;
        for _ in 0..32 {
            let mut req = ApiRequest::get(&path)
                .query("filter", format!("heads/{branch}"))
                .query("$top", "100");
            if let Some(token) = next {
                req = req.query("continuationToken", token);
            }
            let (refs, cursor) = self.api.page::<List<GitRef>>(req, cred).await?;
            if let Some(reference) = refs.value.into_iter().find(|v| v.name == name) {
                return valid_git_revision(&reference.object_id)
                    .then_some(Some(reference.object_id))
                    .ok_or_else(mismatch);
            }
            if cursor.is_none() {
                return Ok(None);
            }
            next = cursor;
        }
        Err(SourceDeliveryError::api(
            None,
            "Azure Git ref listing exceeded its page bound",
        ))
    }
    async fn read_pull(
        &self,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<PullRequest, SourceDeliveryError> {
        let (p, r) = split(&receipt.repository)?;
        id(&receipt.review_id)?;
        let pull: PullRequest = self
            .api
            .json(
                ApiRequest::get(&[
                    p,
                    "_apis",
                    "git",
                    "repositories",
                    r,
                    "pullRequests",
                    &receipt.review_id,
                ]),
                cred,
            )
            .await?;
        pull.require(self, receipt)?;
        Ok(pull)
    }
    pub(super) async fn pull(
        &self,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<PullRequest, SourceDeliveryError> {
        let pr = self.read_pull(receipt, cred).await?;
        pr.require_head(receipt)?;
        if pr.status == "active"
            && self
                .branch_revision(&receipt.repository, &receipt.head_branch, cred)
                .await?
                .as_deref()
                != Some(&receipt.head_revision)
        {
            return Err(syncing());
        }
        Ok(pr)
    }
    async fn find(
        &self,
        req: SourceDeliveryRead<'_>,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Option<PullRequest>, SourceDeliveryError> {
        if !req.include_review {
            return Ok(None);
        }
        if let Some(known) = req.known_review.filter(|v| !v.review_id.is_empty()) {
            if (
                &known.repository,
                &known.target_branch,
                known.head_branch.as_str(),
            ) != (
                &req.target.repository,
                &req.target.target_branch,
                req.head_branch,
            ) {
                return Err(mismatch());
            }
            let pr = self.read_pull(known, cred).await?;
            if pr.status == "completed" {
                pr.require_head(known)?;
            }
            return Ok(Some(pr));
        }
        let Some(number) = self.discover_review(req, cred).await? else {
            return Ok(None);
        };
        // Azure truncates descriptions in listings. Bind and fetch the full review.
        let receipt = SourceReviewReceipt {
            review_id: number.to_string(),
            repository: req.target.repository.clone(),
            target_branch: req.target.target_branch.clone(),
            head_branch: req.head_branch.to_owned(),
            head_revision: String::new(),
        };
        self.read_pull(&receipt, cred).await.map(Some)
    }
    async fn discover_review(
        &self,
        req: SourceDeliveryRead<'_>,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Option<u64>, SourceDeliveryError> {
        let (p, r) = split(&req.target.repository)?;
        let repo = self.repository(&req.target.repository, cred).await?;
        let path = [p, "_apis", "git", "repositories", r, "pullRequests"];
        let source_search = || {
            ApiRequest::get(&path)
                .query("searchCriteria.sourceRepositoryId", &repo.id)
                .query("searchCriteria.sourceRefName", ref_name(req.head_branch))
        };
        let entries: List<Value> = self
            .api
            .json(
                source_search()
                    .query(
                        "searchCriteria.targetRefName",
                        ref_name(&req.target.target_branch),
                    )
                    .query(
                        "searchCriteria.status",
                        if req.include_terminal_reviews {
                            "all"
                        } else {
                            "active"
                        },
                    )
                    .query("$top", "2"),
                cred,
            )
            .await?;
        match entries.value.as_slice() {
            [] => {
                // A retargeted PR cannot authorize silently opening a replacement.
                let others: List<Value> = self
                    .api
                    .json(
                        source_search()
                            .query("searchCriteria.status", "active")
                            .query("$top", "1"),
                        cred,
                    )
                    .await?;
                if others.value.is_empty() {
                    Ok(None)
                } else {
                    Err(mismatch())
                }
            }
            [one] => one["pullRequestId"].as_u64().map(Some).ok_or_else(mismatch),
            _ => Err(SourceDeliveryError::identity(
                "Multiple Azure pull requests match both admitted branches",
            )),
        }
    }
    async fn gate(
        &self,
        pr: &PullRequest,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<policy::Assessment, SourceDeliveryError> {
        if self
            .branch_revision(&receipt.repository, &receipt.target_branch, cred)
            .await?
            .as_deref()
            != Some(revision(&pr.last_merge_target_commit)?)
        {
            return Err(syncing());
        }
        policy::assess(&self.api, pr, cred).await
    }
    async fn terminal(
        &self,
        pr: &PullRequest,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Option<SourceReviewState>, SourceDeliveryError> {
        let state = pr.terminal()?;
        if let Some(SourceReviewState::Merged { merge_revision }) = &state {
            // An active PR can already carry a synthetic lastMergeCommit. A completed PR must
            // name an integration commit that actually reached the originally admitted target.
            let tip = self
                .target_revision(&receipt.repository, &receipt.target_branch, cred)
                .await?;
            if &tip != merge_revision {
                let (project, repo) = split(&receipt.repository)?;
                let diff: Value = self
                    .api
                    .json(
                        ApiRequest::get(&[
                            project,
                            "_apis",
                            "git",
                            "repositories",
                            repo,
                            "diffs",
                            "commits",
                        ])
                        .query("baseVersionType", "commit")
                        .query("baseVersion", merge_revision)
                        .query("targetVersionType", "commit")
                        .query("targetVersion", &tip)
                        .query("$top", "0"),
                        cred,
                    )
                    .await?;
                if diff["baseCommit"] != merge_revision.as_str()
                    || diff["targetCommit"] != tip
                    || diff["commonCommit"] != merge_revision.as_str()
                {
                    return Err(SourceDeliveryError::identity(
                        "Azure integration commit is not on the admitted target branch",
                    ));
                }
            }
        }
        Ok(state)
    }
    async fn observation(
        &self,
        pr: &PullRequest,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewObservation, SourceDeliveryError> {
        if let Some(state) = self.terminal(pr, receipt, cred).await? {
            return Ok(receipt.observation(state));
        }
        match pr.merge_status.as_str() {
            "conflicts" => Ok(receipt.observation(SourceReviewState::Conflict)),
            "succeeded" => {
                let gate = self.gate(pr, receipt, cred).await?;
                Ok(receipt.observation_with_readiness(
                    SourceReviewState::Open {
                        checks: gate.checks,
                    },
                    gate.human_gate,
                    false,
                ))
            }
            "" | "notSet" | "queued" | "rejectedByPolicy" => {
                Ok(receipt.observation(SourceReviewState::Open {
                    checks: SourceChecks::Pending,
                }))
            }
            _ => Err(SourceDeliveryError::api(
                None,
                "Azure could not compute the pull request merge result",
            )),
        }
    }
    async fn review_and_ref(
        &self,
        req: SourceDeliveryRead<'_>,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<(Option<PullRequest>, Option<String>), SourceDeliveryError> {
        tokio::try_join!(
            self.find(req, cred),
            self.branch_revision(&req.target.repository, req.head_branch, cred)
        )
    }
    pub(super) async fn observe(
        &self,
        req: SourceDeliveryRead<'_>,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceDeliverySnapshot, SourceDeliveryError> {
        let (found, head_revision) = self.review_and_ref(req, cred).await?;
        let review = if let Some(pr) = found {
            let sha = revision(&pr.last_merge_source_commit)?;
            if pr.status == "active" && head_revision.as_deref() != Some(sha) {
                return Err(syncing());
            }
            let receipt = SourceReviewReceipt {
                review_id: pr.pull_request_id.to_string(),
                repository: req.target.repository.clone(),
                head_branch: req.head_branch.into(),
                target_branch: req.target.target_branch.clone(),
                head_revision: sha.into(),
            };
            Some(self.observation(&pr, &receipt, cred).await?)
        } else {
            None
        };
        Ok(SourceDeliverySnapshot {
            head_revision,
            review,
        })
    }
    pub(super) async fn inspect(
        &self,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewObservation, SourceDeliveryError> {
        self.observation(&self.pull(receipt, cred).await?, receipt, cred)
            .await
    }
    pub(super) async fn open_or_update(
        &self,
        request: &SourceReviewRequest,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewReceipt, SourceDeliveryError> {
        let title = validated_title(request)?;
        let found = self.review_at_published_head(request, cred).await?;
        let (number, description) = match found {
            Some(found) => self.update_existing(request, &found, cred).await,
            None => self.create_review(request, cred).await,
        }?;
        let receipt = SourceReviewReceipt::for_request(request, number.to_string());
        let current = self.pull(&receipt, cred).await?;
        current.require_metadata(title, &description)?;
        self.release(&creation_key(request))?;
        issues::azure::link_pull_request(
            &self.api,
            request,
            (&current.repository.project.name, &current.artifact()),
            cred,
        )
        .await?;
        Ok(receipt)
    }
    async fn review_at_published_head(
        &self,
        request: &SourceReviewRequest,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Option<PullRequest>, SourceDeliveryError> {
        let (found, head) = self.review_and_ref(request.review_read(), cred).await?;
        if head.as_deref() != Some(&request.head_revision) {
            return Err(syncing());
        }
        Ok(found)
    }
    async fn create_review(
        &self,
        req: &SourceReviewRequest,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<(u64, String), SourceDeliveryError> {
        let (project, repo) = split(&req.target.repository)?;
        let path = [
            project,
            "_apis",
            "git",
            "repositories",
            repo,
            "pullRequests",
        ];
        let description = checked_description(review_body::generated_description(req))?;
        let key = creation_key(req);
        if !self.claim(&key)? {
            return Err(SourceDeliveryError::api(
                None,
                "Azure pull request creation remains uncertain",
            )
            .temporary_review_sync());
        }
        let body = json!({
            "title": req.title.trim(), "description": description,
            "sourceRefName": ref_name(&req.head_branch), "targetRefName": ref_name(&req.target.target_branch),
        });
        let number = match self
            .api
            .json::<Value>(ApiRequest::write(&path, Method::POST, body), cred)
            .await
        {
            Ok(created) => created["pullRequestId"].as_u64().ok_or_else(mismatch),
            Err(error) => {
                self.release_if_rejected(&key, &error)?;
                self.find(req.review_read(), cred)
                    .await?
                    .map(|pr| pr.pull_request_id)
                    .ok_or(error)
            }
        }?;
        Ok((number, description))
    }
    async fn update_existing(
        &self,
        request: &SourceReviewRequest,
        found: &PullRequest,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<(u64, String), SourceDeliveryError> {
        let generated = review_body::generated_description(request);
        if found.status != "active"
            || found.auto_complete_set_by.is_some()
            || found.completion_queue_time.is_some()
        {
            return Err(SourceDeliveryError::identity(
                "Azure pull request is closed or already scheduled for completion",
            ));
        }
        let receipt = SourceReviewReceipt::for_request(request, found.pull_request_id.to_string());
        found.require_head(&receipt)?;
        let description = checked_description(review_body::refresh_description(
            &found.description,
            &generated,
            "Azure pull request",
        )?)?;
        let title = request.title.trim();
        if found.title != title || found.description != description {
            self.edit(
                &receipt,
                json!({"title":title,"description":description}),
                cred,
            )
            .await?;
        }
        Ok((found.pull_request_id, description))
    }
    async fn edit(
        &self,
        receipt: &SourceReviewReceipt,
        body: Value,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Value, SourceDeliveryError> {
        let (p, r) = split(&receipt.repository)?;
        self.api
            .json(
                ApiRequest::write(
                    &[
                        p,
                        "_apis",
                        "git",
                        "repositories",
                        r,
                        "pullRequests",
                        &receipt.review_id,
                    ],
                    Method::PATCH,
                    body,
                ),
                cred,
            )
            .await
    }
    async fn merged_revision(
        &self,
        pr: &PullRequest,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Option<String>, SourceDeliveryError> {
        match self.terminal(pr, receipt, cred).await? {
            Some(SourceReviewState::Merged { merge_revision }) => {
                self.release(&merge_key(receipt))?;
                Ok(Some(merge_revision))
            }
            _ => Ok(None),
        }
    }
    pub(super) async fn merge(
        &self,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
        checkpoint: &dyn SourceReviewCheckpoint,
    ) -> Result<SourceMergeRequestOutcome, SourceDeliveryError> {
        let pr = self.pull(receipt, cred).await?;
        if self.merged_revision(&pr, receipt, cred).await?.is_some() {
            return Ok(SourceMergeRequestOutcome::Accepted);
        }
        if let Some(blocker) = pr.merge_blocker()? {
            return Ok(blocker);
        }
        let gate = self.gate(&pr, receipt, cred).await?;
        if !gate.ready {
            return Ok(SourceMergeRequestOutcome::Pending);
        }
        if feedback::reconcile_merge(self, receipt, cred, checkpoint).await? {
            return Ok(SourceMergeRequestOutcome::ReviewBlocked);
        }
        self.submit_completion(receipt, (&pr, gate.strategy), cred)
            .await
    }
    async fn submit_completion(
        &self,
        receipt: &SourceReviewReceipt,
        approval: (&PullRequest, &str),
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceMergeRequestOutcome, SourceDeliveryError> {
        let (approved, strategy) = approval;
        let current = self.pull(receipt, cred).await?;
        let key = merge_key(receipt);
        if !current.still_mergeable(approved)? || !self.claim(&key)? {
            return Ok(SourceMergeRequestOutcome::Pending);
        }
        let body = json!({
            "status": "completed",
            "lastMergeSourceCommit": {"commitId": receipt.head_revision},
            "completionOptions": {
                "mergeStrategy": strategy,
                "deleteSourceBranch": false,
                "bypassPolicy": false,
            },
        });
        match self.edit(receipt, body, cred).await {
            Ok(_) => Ok(SourceMergeRequestOutcome::Accepted),
            Err(error) => {
                self.release_if_rejected(&key, &error)?;
                if error.api_status() == Some(409) {
                    // Azure atomically rejected the stale source SHA. The next poll rereads both refs.
                    return Ok(SourceMergeRequestOutcome::Pending);
                }
                Err(error)
            }
        }
    }
    fn release_if_rejected(
        &self,
        key: &str,
        error: &SourceDeliveryError,
    ) -> Result<(), SourceDeliveryError> {
        if matches!(error.api_status(), Some(400..=499)) {
            self.release(key)?;
        }
        Ok(())
    }
    pub(super) async fn withdraw(
        &self,
        receipt: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceMergeWithdrawal, SourceDeliveryError> {
        let pr = self.pull(receipt, cred).await?;
        let key = merge_key(receipt);
        if let Some(merge_revision) = self.merged_revision(&pr, receipt, cred).await? {
            return Ok(SourceMergeWithdrawal::Merged { merge_revision });
        }
        if self
            .effects
            .lock()
            .map_err(|_| SourceDeliveryError::Unavailable)?
            .contains(&key)
            || pr.auto_complete_set_by.is_some()
            || pr.completion_queue_time.is_some() && pr.status == "active"
        {
            return Err(SourceDeliveryError::identity(
                "Azure completion remains outstanding; waiting for its terminal result",
            ));
        }
        Ok(SourceMergeWithdrawal::Withdrawn)
    }
}
fn validated_title(request: &SourceReviewRequest) -> Result<&str, SourceDeliveryError> {
    if !valid_delivery_description(&request.description)
        || !request
            .issue_link
            .as_deref()
            .is_none_or(valid_delivery_description)
    {
        return Err(SourceDeliveryError::Rejected);
    }
    let title = request.title.trim();
    if title.is_empty() || title.encode_utf16().count() > 400 {
        return Err(SourceDeliveryError::identity(
            "Azure pull request title must be 1–400 characters",
        ));
    }
    Ok(title)
}
fn creation_key(request: &SourceReviewRequest) -> String {
    format!(
        "create\0{}\0{}\0{}",
        request.target.repository, request.target.target_branch, request.head_branch
    )
}
fn merge_key(receipt: &SourceReviewReceipt) -> String {
    format!("merge\0{}\0{}", receipt.repository, receipt.review_id)
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
