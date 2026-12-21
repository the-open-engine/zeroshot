//! Trusted issue effects, serialized across all issue nodes in one run.
use std::collections::BTreeMap;
use std::sync::Arc;
use async_trait::async_trait;
use openengine_cluster_protocol::{EnvironmentVariableName, SourceForgeIdentity, WorkerOutcome};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio::time::{Instant, Duration};
use crate::native_v2_contract::{AdmittedRun, NodeInvocation, NodeRuntimeBinding};
use crate::native_v2_runner::{
    DriverControl, DriverInvocation, NodeDriver, NodeRunnerError, NodeSession, ResolvedEnvironment,
    SessionFactory, LiveOutput, LiveOutputStream,
};
use crate::source_code_provider::adapters::{
    issues::{azure, IssueApi, IssueFailure, IssueRequest},
    core::network::ForgeNetwork,
};
pub(crate) mod access;
pub mod contract;
pub(crate) mod destination;
mod discussion;
mod driver;
mod store;
pub(crate) use driver::IssueDriver;
pub use contract::{ISSUE_DELIVERY_WORKER_REF, issue_input_schema, issue_result_schema};
pub use store::{IssuePublication, IssuePublicationStore, LocalIssuePublicationStore};
use contract::IssueEntry;
use destination::{Destination, classify};

pub(crate) fn failure(message: impl Into<String>) -> NodeRunnerError {
    NodeRunnerError::DriverDetail(message.into())
}

pub(crate) fn has_issues(admitted: &AdmittedRun) -> bool {
    admitted
        .runtime
        .nodes()
        .values()
        .any(|b| matches!(b, NodeRuntimeBinding::IssueDelivery { .. }))
}

pub(crate) struct IssueDeliveryAdapter {
    lineage: openengine_cluster_protocol::RunId,
    forge: SourceForgeIdentity,
    api: IssueApi,
    store: Arc<dyn IssuePublicationStore>,
    /// Shared by every issue node and mapped invocation in this candidate.
    serial: Arc<Mutex<Option<Instant>>>,
}
impl IssueDeliveryAdapter {
    async fn prepare(
        &self,
        input: &Value,
        binding: &NodeRuntimeBinding,
        token: Option<&str>,
    ) -> Result<Vec<(IssueEntry, Destination)>, NodeRunnerError> {
        let NodeRuntimeBinding::IssueDelivery {
            max_issues,
            destinations,
            ..
        } = binding
        else {
            return Err(NodeRunnerError::InvalidRole);
        };
        let list = input
            .as_object()
            .filter(|o| o.len() == 1)
            .and_then(|o| o.get("issues"))
            .and_then(Value::as_array)
            .ok_or_else(|| failure("issue delivery input must contain only an issues list"))?;
        if list.len() > usize::from(*max_issues) {
            return Err(failure(format!(
                "issues entry {} exceeds maxIssues ({max_issues})",
                usize::from(*max_issues) + 1
            )));
        }
        let named = access::named(binding)?;
        let mut allowed = if named {
            let base = crate::source_code_provider::adapters::core::forge_base_url(&self.forge)
                .map_err(|e| failure(e.to_string()))?;
            destinations
                .as_deref()
                .ok_or_else(|| failure("named issue connections require explicit destinations"))?
                .iter()
                .map(|url| {
                    let dest =
                        destination::named_container(url, self.forge.provider.as_str(), &base)?;
                    Ok((dest.repository.clone(), dest))
                })
                .collect::<Result<_, NodeRunnerError>>()?
        } else {
            allowed_destinations(&self.forge, destinations.as_deref())?
        };
        let mut entries = Vec::with_capacity(list.len());
        for (index, value) in list.iter().enumerate() {
            let result = self
                .prepare_entry(value, &mut allowed, (token, named))
                .await;
            entries.push(result.map_err(|e| failure(format!("issues entry {}: {e}", index + 1)))?);
        }
        Ok(entries)
    }

    async fn prepare_entry(
        &self,
        value: &Value,
        allowed: &mut BTreeMap<String, Destination>,
        context: (Option<&str>, bool),
    ) -> Result<(IssueEntry, Destination), NodeRunnerError> {
        if !value.is_object() {
            return Err(failure("issue entry must be an object"));
        }
        let entry: IssueEntry = serde_json::from_value(value.clone())
            .map_err(|_| failure("invalid or unknown issue fields"))?;
        let (token, named) = context;
        let mut dest = if named
            && let Ok(d) = crate::source_code_provider::adapters::core::comment_destination_for(
                &entry.url,
                &self.forge,
            )
            && let Some(pull) = destination::pull_destination(d)
        {
            pull
        } else {
            classify(&entry.url, &self.forge)?
        };
        validate_entry(&entry, &dest)?;
        if let Some(api) = &self.api.boards {
            validate_tags(&entry)?;
            if dest.pull.is_none() && !allowed.contains_key(&dest.repository) {
                let matched = azure::allowed_project(api, &dest.repository, allowed, token).await?;
                allowed.insert(dest.repository.clone(), matched);
            }
        }
        let scope = allowed
            .get(&dest.repository)
            .ok_or_else(|| failure("URL is outside destinations"))?;
        if dest.pull.is_none() {
            // Build issue URLs from the canonical grant, including Azure project GUID aliases.
            let number = dest.issue;
            dest.clone_from(scope);
            dest.issue = number;
        }
        Ok((entry, dest))
    }
    async fn publish(
        &self,
        invocation: &DriverInvocation,
        control: &DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let field = EnvironmentVariableName::new(self.api.credential_field().map_err(failure)?)
            .map_err(|_| NodeRunnerError::Driver)?;
        let token = invocation.environment.get(&field).filter(|t| !t.is_empty());
        let entries = tokio::select! { biased;
            _=cancelled(control)=>return Err(NodeRunnerError::Cancelled),
            result=self.prepare(&invocation.node.input, &invocation.node.binding, token)=>result?,
        };
        if entries.is_empty() {
            return Ok(outcome(Vec::new()));
        }
        let token = token.ok_or_else(|| failure("issue delivery forge token is missing"))?;
        let mut guard = tokio::select! {
            _=cancelled(control)=>return Err(NodeRunnerError::Cancelled),
            guard=self.serial.lock()=>guard,
        };
        let secrets = invocation
            .environment
            .iter()
            .map(|(_, value)| value.to_owned())
            .collect::<Vec<_>>();
        tokio::select! { biased;
            _=cancelled(control)=>return Err(NodeRunnerError::Cancelled),
            result=self.api.require_supported(token)=>result.map_err(|error| failure(
                crate::native_v2_delivery::command::redact(&format!(
                    "issue delivery forge unusable: server version check failed: {}", error.message
                ), &secrets)
            ))?,
        }
        let mut labels = BTreeMap::new();
        let mut output = Vec::new();
        let mut failures = Vec::new();
        for (index, (entry, destination)) in entries.iter().enumerate() {
            let result = if let Some(pull) = &destination.pull {
                self.publish_discussion(pull, (entry, index), (invocation, control))
                    .await
            } else {
                self.write_entry(EntryWrite {
                    entry,
                    destination,
                    node: invocation.node.reference.node.as_str(),
                    token,
                    control,
                    next_content: &mut guard,
                    label_cache: &mut labels,
                })
                .await
            };
            match result {
                Ok(url) => output.push(json!({"url":url})),
                Err(error) => {
                    let mut message = format!("issues entry {}: {}", index + 1, error.message);
                    if error.stop {
                        message.push_str("; forge unusable; stopped the list; continue the run to send unrecorded writes");
                    }
                    let message = crate::native_v2_delivery::command::redact(&message, &secrets);
                    control
                        .emit_final(LiveOutput::diagnostic(
                            openengine_cluster_protocol::FailureDiagnosticKind::Failure,
                            message.clone(),
                        ))
                        .await?;
                    failures.push(message);
                    if error.stop {
                        break;
                    }
                }
            }
        }
        if !failures.is_empty() {
            let summary = crate::native_v2_runner::bounded_log_text(
                failures.join("; "),
                crate::native_v2_runner::MAX_LIVE_OUTPUT_BYTES / 4,
            );
            return Err(failure(format!(
                "{summary}; see run logs for every entry failure"
            )));
        }
        Ok(outcome(output))
    }
    async fn write_entry(&self, mut write: EntryWrite<'_>) -> Result<String, IssueFailure> {
        let entry = write.entry;
        let node = write.node;
        let control = write.control;
        let mut destination = write.destination.clone();
        let label_ids = self.label_ids(&mut write).await?;
        let mut reused = false;
        if destination.issue.is_none() {
            let key = digest(&json!([
                node,
                "issue",
                destination.repository_url,
                entry.title,
                entry.body.as_deref().unwrap_or_default()
            ]));
            let (url, known) = self
                .publish_effect(&mut write, &key, IssueEffect::Create(&label_ids))
                .await?;
            destination = self.recorded_destination(&url, &destination)?;
            reused = known;
        }
        let url = destination.issue_url(
            destination
                .issue
                .ok_or_else(|| IssueFailure::unavailable("missing issue number"))?,
        );
        if (write.destination.issue.is_some() || reused)
            && (self.api.github() || self.api.forgejo())
        {
            during(
                write.control,
                self.api.numbered_issue(&destination, write.token),
            )
            .await?;
        }
        if write.destination.issue.is_some() {
            self.edit(&write, &destination).await?;
        }
        if write.destination.issue.is_some() || reused {
            self.change_labels(&write, &destination, &label_ids).await?;
        }
        if self.api.github()
            && (entry
                .labels
                .as_ref()
                .is_some_and(|labels| !labels.is_empty())
                || entry
                    .remove_labels
                    .as_ref()
                    .is_some_and(|labels| !labels.is_empty()))
        {
            // Record the create first so a continuation can repair labels on the same issue.
            let observed = during(
                write.control,
                self.api.numbered_issue(&destination, write.token),
            )
            .await?;
            crate::source_code_provider::adapters::issues::verify_github_labels(&observed, entry)?;
        }
        let mut positions = BTreeMap::<&str, usize>::new();
        for text in entry.comments.as_deref().unwrap_or_default() {
            let position = positions.entry(text).or_default();
            *position += 1;
            let key = digest(&json!([node, "comment", url, text, *position]));
            self.publish_effect(&mut write, &key, IssueEffect::Comment(&destination, text))
                .await?;
        }
        if entry.close == Some(true) {
            self.close(&write, &destination).await?;
            self.log(control, &url).await?;
        }
        Ok(url)
    }
    /// Persist the operation before sending it. Only its owning execution can send a fresh POST.
    async fn publish_effect(
        &self,
        write: &mut EntryWrite<'_>,
        key: &str,
        effect: IssueEffect<'_>,
    ) -> Result<(String, bool), IssueFailure> {
        let previous = self
            .store
            .load(key)
            .await
            .map_err(IssueFailure::unavailable)?;
        let reused = previous.is_some();
        let record = match previous {
            Some(IssuePublication::Confirmed(url)) => {
                if let IssueEffect::Comment(dest, _) = effect
                    && dest.issue.map(|n| dest.issue_url(n)).as_ref() != Some(&url)
                {
                    return Err(IssueFailure::unavailable(
                        "invalid recorded issue comment URL",
                    ));
                }
                return Ok((url, true));
            }
            Some(record @ IssuePublication::Attempted { .. }) => record,
            Some(IssuePublication::Comment(_)) => {
                return Err(IssueFailure::unavailable(
                    "invalid issue publication record",
                ));
            }
            None => {
                self.pause(write).await?;
                let author = if let Some(api) = &self.api.tracker {
                    use crate::source_code_provider::SourceCommentAuthority;
                    Some(during(write.control, api.actor(write.credential())).await?)
                } else {
                    None
                };
                IssuePublication::Attempted {
                    author,
                    operation: publication_id()?,
                }
            }
        };
        let IssuePublication::Attempted { operation, author } = &record else {
            unreachable!()
        };
        let mut reserved = false;
        let result = if reused {
            self.recover_effect(write, effect, (operation, author.as_deref()))
                .await
        } else {
            let attempt = IssueAttempt {
                operation,
                reserve: Box::pin(async {
                    self.store
                        .compare_and_set(key, None, Some(&record))
                        .await
                        .map_err(|error| {
                            crate::source_code_provider::SourceDeliveryError::api(None, error)
                        })?;
                    reserved = true;
                    Ok(())
                }),
            };
            let response = match effect {
                IssueEffect::Create(labels) => self
                    .create(write, (labels, attempt))
                    .await
                    .map(|n| write.destination.issue_url(n)),
                IssueEffect::Comment(dest, body) => self
                    .comment(write, dest, (body, attempt))
                    .await
                    .map(|()| dest.issue_url(dest.issue.expect("comment on resolved issue"))),
            };
            self.content_finished(write);
            response
        };
        let url = match result {
            Ok(url) => url,
            Err(e) => {
                if reserved
                    && e.status
                        .is_some_and(|s| (400..500).contains(&s) && s != 408)
                {
                    self.store
                        .compare_and_set(key, Some(&record), None)
                        .await
                        .map_err(IssueFailure::unavailable)?;
                }
                return Err(e);
            }
        };
        self.store
            .compare_and_set(
                key,
                Some(&record),
                Some(&IssuePublication::Confirmed(url.clone())),
            )
            .await
            .map_err(IssueFailure::unavailable)?;
        self.log(write.control, &url).await?;
        Ok((url, reused))
    }
    async fn recover_effect(
        &self,
        write: &EntryWrite<'_>,
        effect: IssueEffect<'_>,
        identity: (&str, Option<&str>),
    ) -> Result<String, IssueFailure> {
        let (operation, author) = identity;
        let cred = write.credential();
        let url = match effect {
            IssueEffect::Create(_) => write.destination.repository_url.clone(),
            IssueEffect::Comment(dest, _) => {
                dest.issue_url(dest.issue.expect("comment on resolved issue"))
            }
        };
        let unknown = || unconfirmed(&url);
        let api = self.api.tracker.as_ref().ok_or_else(unknown)?;
        let author = author.ok_or_else(unknown)?;
        match effect {
            IssueEffect::Create(_) => {
                let dest = write.destination;
                let number = during(
                    write.control,
                    api.recover_create(dest, (write.entry, operation, author), cred),
                )
                .await
                .map_err(|_| unknown())?;
                Ok(dest.issue_url(number))
            }
            IssueEffect::Comment(dest, text) => {
                during(
                    write.control,
                    api.recover_comment(dest, (text, operation, author), cred),
                )
                .await
                .map_err(|_| unknown())?;
                Ok(url)
            }
        }
    }
    async fn create(
        &self,
        write: &EntryWrite<'_>,
        labels_and_attempt: (&[u64], IssueAttempt<'_>),
    ) -> Result<u64, IssueFailure> {
        let (label_ids, attempt) = labels_and_attempt;
        if let Some(api) = &self.api.tracker {
            return during(
                write.control,
                api.create(
                    write.destination,
                    (write.entry, attempt),
                    write.credential(),
                ),
            )
            .await;
        }
        if let Some(api) = &self.api.boards {
            return during(
                write.control,
                azure::create(
                    api,
                    write.destination,
                    (write.entry, attempt),
                    write.credential(),
                ),
            )
            .await;
        }
        attempt.reserve.await?;
        let value = self
            .request(
                write.control,
                IssueRequest {
                    method: Method::POST,
                    path: &self.api.issue_path(write.destination),
                    body: Some(self.api.create_body(write.entry, label_ids)),
                    token: write.token,
                },
            )
            .await?;
        value[if self.api.gitlab() { "iid" } else { "number" }]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                IssueFailure::unavailable("create response has no issue number; write unrecorded")
            })
    }
    async fn comment(
        &self,
        write: &EntryWrite<'_>,
        destination: &Destination,
        comment: (&str, IssueAttempt<'_>),
    ) -> Result<(), IssueFailure> {
        if let Some(api) = &self.api.tracker {
            return during(
                write.control,
                api.managed_comment(destination, comment, write.credential()),
            )
            .await;
        }
        let (text, attempt) = comment;
        if let Some(api) = &self.api.boards {
            return during(write.control, async {
                let id = destination
                    .issue
                    .ok_or(crate::source_code_provider::SourceDeliveryError::Rejected)?;
                let item =
                    azure::work_item(api, &destination.repository, id, write.credential()).await?;
                azure::append_comment(api, &item, (text, Some(attempt)), write.credential())
                    .await
                    .map(|_| ())
            })
            .await;
        }
        let mut path = self.api.issue_path(destination);
        path.push(
            if self.api.gitlab() {
                "notes"
            } else {
                "comments"
            }
            .into(),
        );
        attempt.reserve.await?;
        self.request(
            write.control,
            IssueRequest {
                method: Method::POST,
                path: &path,
                body: Some(self.api.comment_body(text)),
                token: write.token,
            },
        )
        .await
        .map(|_| ())
    }
    async fn edit(
        &self,
        write: &EntryWrite<'_>,
        destination: &Destination,
    ) -> Result<(), IssueFailure> {
        let entry = write.entry;
        if self.api.tracker.is_some() || (entry.title.is_none() && entry.body.is_none()) {
            return Ok(());
        }
        if let Some(api) = &self.api.boards {
            return during(
                write.control,
                azure::change(
                    api,
                    destination,
                    azure::Change::Edit(entry),
                    write.credential(),
                ),
            )
            .await;
        }
        let mut fields = serde_json::Map::new();
        if let Some(title) = &entry.title {
            fields.insert("title".into(), json!(title));
        }
        if let Some(body) = &entry.body {
            if self.api.gitlab() {
                fields.insert(
                    "description".into(),
                    json!(
                        crate::source_code_provider::adapters::core::gitlab::literal_issue_body(
                            body
                        )
                    ),
                );
            } else {
                fields.insert("body".into(), json!(body));
            }
        }
        self.request(
            write.control,
            IssueRequest {
                method: if self.api.gitlab() {
                    Method::PUT
                } else {
                    Method::PATCH
                },
                path: &self.api.issue_path(destination),
                body: Some(Value::Object(fields)),
                token: write.token,
            },
        )
        .await?;
        Ok(())
    }
    async fn close(
        &self,
        write: &EntryWrite<'_>,
        destination: &Destination,
    ) -> Result<(), IssueFailure> {
        if let Some(api) = &self.api.tracker {
            return during(write.control, api.close(destination, write.credential())).await;
        }
        if let Some(api) = &self.api.boards {
            return during(
                write.control,
                azure::change(api, destination, azure::Change::Close, write.credential()),
            )
            .await;
        }
        let (method, body) = if self.api.gitlab() {
            (Method::PUT, json!({"state_event":"close"}))
        } else {
            (Method::PATCH, json!({"state":"closed"}))
        };
        self.request(
            write.control,
            IssueRequest {
                method,
                path: &self.api.issue_path(destination),
                body: Some(body),
                token: write.token,
            },
        )
        .await
        .map(|_| ())
    }
    fn recorded_destination(
        &self,
        url: &str,
        destination: &Destination,
    ) -> Result<Destination, IssueFailure> {
        let recorded = classify(url, &self.forge)
            .map_err(|_| IssueFailure::unavailable("invalid recorded issue URL"))?;
        if recorded.repository_url != destination.repository_url || recorded.issue.is_none() {
            return Err(IssueFailure::unavailable(
                "recorded issue URL does not match its destination",
            ));
        }
        Ok(recorded)
    }
    async fn label_ids(&self, write: &mut EntryWrite<'_>) -> Result<Vec<u64>, IssueFailure> {
        let entry = write.entry;
        let destination = write.destination;
        let mut label_ids = Vec::new();
        if self.api.forgejo()
            && (entry.labels.as_ref().is_some_and(|l| !l.is_empty())
                || entry.remove_labels.as_ref().is_some_and(|l| !l.is_empty()))
        {
            if let std::collections::btree_map::Entry::Vacant(slot) =
                write.label_cache.entry(destination.repository_url.clone())
            {
                let labels = tokio::select! { biased;
                    _=cancelled(write.control)=>return Err(IssueFailure::unavailable("issue delivery cancelled")),
                    labels=self.api.labels(destination, write.token)=>labels?,
                };
                slot.insert(labels);
            }
            let labels = &write.label_cache[&destination.repository_url];
            for label in entry.labels.as_deref().unwrap_or_default() {
                label_ids.push(*labels.get(label).ok_or_else(|| IssueFailure {
                    stop: false,
                    message: format!("unknown Forgejo label: {label}"),
                    status: None,
                })?);
            }
        }
        Ok(label_ids)
    }
    async fn change_labels(
        &self,
        write: &EntryWrite<'_>,
        destination: &Destination,
        ids: &[u64],
    ) -> Result<(), IssueFailure> {
        let add = write.entry.labels.as_deref().unwrap_or_default();
        let remove = write.entry.remove_labels.as_deref().unwrap_or_default();
        if let Some(api) = &self.api.tracker {
            let edit = write.destination.issue.is_some();
            if add.is_empty()
                && remove.is_empty()
                && !(edit && (write.entry.title.is_some() || write.entry.body.is_some()))
            {
                return Ok(());
            }
            return during(
                write.control,
                api.update(destination, (write.entry, edit), write.credential()),
            )
            .await;
        }
        let mut path = self.api.issue_path(destination);
        if let Some(api) = &self.api.boards {
            if add.is_empty() && remove.is_empty() {
                return Ok(());
            }
            during(
                write.control,
                azure::change(
                    api,
                    destination,
                    azure::Change::Tags(write.entry),
                    write.credential(),
                ),
            )
            .await?;
            return self
                .log(
                    write.control,
                    &destination.issue_url(destination.issue.unwrap_or_default()),
                )
                .await;
        }
        if self.api.gitlab() {
            for (field, labels) in [("add_labels", add), ("remove_labels", remove)] {
                if !labels.is_empty() {
                    self.request(
                        write.control,
                        IssueRequest {
                            method: Method::PUT,
                            path: &path,
                            body: Some(json!({field:labels.join(",")})),
                            token: write.token,
                        },
                    )
                    .await?;
                    self.log(
                        write.control,
                        &destination.issue_url(destination.issue.unwrap_or_default()),
                    )
                    .await?;
                }
            }
        } else {
            path.push("labels".into());
            if !add.is_empty() {
                let body = if self.api.forgejo() {
                    json!({"labels":ids})
                } else {
                    json!({"labels":add})
                };
                self.request(
                    write.control,
                    IssueRequest {
                        method: Method::POST,
                        path: &path,
                        body: Some(body),
                        token: write.token,
                    },
                )
                .await?;
                self.log(
                    write.control,
                    &destination.issue_url(destination.issue.unwrap_or_default()),
                )
                .await?;
            }
            for name in remove {
                let label = if self.api.forgejo() {
                    let Some(id) = write
                        .label_cache
                        .get(&destination.repository_url)
                        .and_then(|l| l.get(name))
                    else {
                        continue;
                    };
                    id.to_string()
                } else {
                    name.clone()
                };
                let mut removal = path.clone();
                removal.push(label);
                if let Err(error) = self
                    .request(
                        write.control,
                        IssueRequest {
                            method: Method::DELETE,
                            path: &removal,
                            body: None,
                            token: write.token,
                        },
                    )
                    .await
                {
                    if error.status != Some(404) || error.stop {
                        return Err(error);
                    }
                    // Both a missing label and a missing issue return 404: prove the issue exists.
                    self.request(
                        write.control,
                        IssueRequest {
                            method: Method::GET,
                            path: &self.api.issue_path(destination),
                            body: None,
                            token: write.token,
                        },
                    )
                    .await?;
                }
                self.log(
                    write.control,
                    &destination.issue_url(destination.issue.unwrap_or_default()),
                )
                .await?;
            }
        }
        Ok(())
    }
    async fn request(
        &self,
        control: &DriverControl,
        request: IssueRequest<'_>,
    ) -> Result<Value, IssueFailure> {
        during(control, self.api.request(request)).await
    }
    async fn pause(&self, write: &mut EntryWrite<'_>) -> Result<(), IssueFailure> {
        if self.api.github() {
            if let Some(next) = *write.next_content {
                tokio::select! { _=cancelled(write.control)=>return Err(IssueFailure::unavailable("issue delivery cancelled")), _=tokio::time::sleep_until(next)=>{} }
            }
            *write.next_content = Some(Instant::now() + Duration::from_secs(1));
        }
        Ok(())
    }
    fn content_finished(&self, write: &mut EntryWrite<'_>) {
        if self.api.github() {
            *write.next_content = Some(Instant::now() + Duration::from_secs(1));
        }
    }
    async fn log(&self, control: &DriverControl, url: &str) -> Result<(), IssueFailure> {
        control
            .emit_final(
                LiveOutput::new(
                    LiveOutputStream::System,
                    format!("Issue delivery wrote {url}"),
                )
                .map_err(|e| IssueFailure::unavailable(e.to_string()))?,
            )
            .await
            .map_err(|e| IssueFailure::unavailable(e.to_string()))
    }
}
enum IssueEffect<'a> {
    Create(&'a [u64]),
    Comment(&'a Destination, &'a str),
}
/// Providers reserve after read-only checks and immediately before their first mutation.
pub(crate) struct IssueAttempt<'a> {
    pub operation: &'a str,
    pub reserve: futures_util::future::BoxFuture<
        'a,
        Result<(), crate::source_code_provider::SourceDeliveryError>,
    >,
}
struct EntryWrite<'a> {
    entry: &'a IssueEntry,
    destination: &'a Destination,
    node: &'a str,
    token: &'a str,
    control: &'a DriverControl,
    next_content: &'a mut Option<Instant>,
    label_cache: &'a mut BTreeMap<String, BTreeMap<String, u64>>,
}
impl EntryWrite<'_> {
    fn credential(&self) -> crate::source_code_provider::SourceDeliveryCredential<'_> {
        crate::source_code_provider::SourceDeliveryCredential::token(self.token)
    }
}
async fn during<T, E: Into<IssueFailure>>(
    control: &DriverControl,
    request: impl Future<Output = Result<T, E>>,
) -> Result<T, IssueFailure> {
    tokio::select! { biased;
        _=cancelled(control)=>Err(IssueFailure::unavailable("issue delivery cancelled")),
        result=request=>result.map_err(Into::into),
    }
}
async fn cancelled(control: &DriverControl) {
    let mut control = control.clone();
    control.cancelled().await;
}
/// Linear requires UUIDv4 for caller-owned issue and comment IDs.
pub(crate) fn publication_id() -> Result<String, IssueFailure> {
    let mut random = [0; 16];
    getrandom::fill(&mut random)
        .map_err(|_| IssueFailure::unavailable("issue publication randomness unavailable"))?;
    Ok(uuid::Builder::from_random_bytes(random)
        .into_uuid()
        .to_string())
}
fn unconfirmed(destination: &str) -> IssueFailure {
    IssueFailure::unavailable(format!(
        "delivery_unconfirmed: cannot prove the previous issue write at {destination}"
    ))
}
fn digest(value: &Value) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).expect("JSON value"))
    )
}
fn outcome(issues: Vec<Value>) -> WorkerOutcome {
    WorkerOutcome::Verifier {
        output: json!({"issues":issues}),
        signals: BTreeMap::new(),
        diagnostic: Value::Null,
        artifacts: Vec::new(),
    }
}
fn validate_entry(entry: &IssueEntry, destination: &Destination) -> Result<(), NodeRunnerError> {
    if destination.pull.is_some() {
        if entry.title.is_some()
            || entry.body.is_some()
            || entry.labels.is_some()
            || entry.remove_labels.is_some()
            || entry.close.is_some()
            || entry.comments.as_ref().is_none_or(Vec::is_empty)
        {
            return Err(failure("pull request entries support only comments"));
        }
        if entry.comments.iter().flatten().any(|v| {
            v.trim().is_empty()
                || v.len() > crate::native_v2_comment_delivery::MAX_BODY_BYTES - 100
                || v.contains("<!-- zeroshot-")
        }) {
            return Err(failure("invalid pull request comment body"));
        }
    }
    if destination.issue.is_none() {
        if entry.title.is_none() {
            return Err(failure("repository URL requires title"));
        }
        if entry.remove_labels.is_some() || entry.close.is_some() {
            return Err(failure("removeLabels and close require an issue URL"));
        }
    }
    for (name, list) in [
        ("labels", &entry.labels),
        ("removeLabels", &entry.remove_labels),
        ("comments", &entry.comments),
    ] {
        if list.as_ref().is_some_and(|list| list.len() > 100) {
            return Err(failure(format!("{name} exceeds 100 items")));
        }
    }
    if entry.labels.as_deref().unwrap_or_default().iter().any(|l| {
        entry
            .remove_labels
            .as_deref()
            .unwrap_or_default()
            .contains(l)
    }) {
        return Err(failure("label appears in both labels and removeLabels"));
    }
    Ok(())
}
fn validate_tags(entry: &IssueEntry) -> Result<(), NodeRunnerError> {
    let add = entry.labels.as_deref().unwrap_or_default();
    let remove = entry.remove_labels.as_deref().unwrap_or_default();
    for tag in add.iter().chain(remove) {
        if tag.is_empty()
            || tag.trim() != tag
            || tag.contains([',', ';'])
            || tag.chars().any(char::is_control)
            || tag.chars().count() > 400
        {
            return Err(failure("invalid Azure Boards tag"));
        }
    }
    if remove
        .iter()
        .any(|r| add.iter().any(|a| a.eq_ignore_ascii_case(r)))
    {
        return Err(failure("tag appears in both labels and removeLabels"));
    }
    Ok(())
}
pub(crate) fn allowed_destinations(
    forge: &SourceForgeIdentity,
    values: Option<&[String]>,
) -> Result<BTreeMap<String, Destination>, NodeRunnerError> {
    use crate::source_code_provider::adapters::core::{
        azure_devops::urls, forge_base_url, AZURE_DEVOPS_PROVIDER_ID,
    };
    let base = forge_base_url(forge).map_err(|e| failure(e.to_string()))?;
    let default;
    let values = if let Some(values) = values {
        values
    } else {
        let repo = forge.repository.as_str();
        let url = if forge.provider.as_str() == AZURE_DEVOPS_PROVIDER_ID {
            let (project, _) = repo
                .split_once('/')
                .ok_or_else(|| failure("expected Azure project/repository identity"))?;
            urls::web_url(&base, &[project])
                .ok_or_else(|| failure("invalid Azure project URL"))?
                .to_string()
        } else {
            format!("{}/{repo}", base.as_str().trim_end_matches('/'))
        };
        default = [url];
        &default
    };
    values
        .iter()
        .map(|value| {
            let destination = classify(value, forge)?;
            if destination.issue.is_some() {
                return Err(failure("destinations must contain repository URLs"));
            }
            Ok((destination.repository.clone(), destination))
        })
        .collect()
}
fn open_issue_session(
    invocation: &NodeInvocation,
) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
    if invocation.worker.as_str() != ISSUE_DELIVERY_WORKER_REF
        || !matches!(invocation.binding, NodeRuntimeBinding::IssueDelivery { .. })
    {
        return Err(NodeRunnerError::InvalidRole);
    }
    Ok(Arc::new(
        crate::native_v2_candidate::stateless::StatelessSession::default(),
    ))
}
#[async_trait]
impl SessionFactory for IssueDeliveryAdapter {
    async fn open(
        &self,
        invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        open_issue_session(invocation)
    }
}
fn validate_invocation(invocation: &DriverInvocation) -> Result<(), NodeRunnerError> {
    if invocation.role != crate::native_v2_runner::NodeRole::Verifier
        || invocation.node.worker.as_str() != ISSUE_DELIVERY_WORKER_REF
        || !matches!(&invocation.response, crate::native_v2_runner::NodeResponseContract::Verifier{output,signals,diagnostic} if Some(output)==issue_result_schema().ok().as_ref() && signals.is_empty() && *diagnostic==openengine_cluster_protocol::PayloadType::Null)
    {
        return Err(NodeRunnerError::InvalidRole);
    }
    Ok(())
}
#[async_trait]
impl NodeDriver for IssueDeliveryAdapter {
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        validate_invocation(&invocation)?;
        self.publish(&invocation, &control).await
    }
}
#[cfg(test)]
mod tests;
