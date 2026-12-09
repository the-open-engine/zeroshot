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
pub mod contract;
pub(crate) mod destination;
mod store;
pub use contract::{ISSUE_DELIVERY_WORKER_REF, issue_input_schema, issue_result_schema};
pub use store::{IssuePublicationStore, LocalIssuePublicationStore};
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
    forge: SourceForgeIdentity,
    api: IssueApi,
    store: Arc<dyn IssuePublicationStore>,
    /// Shared by every issue node and mapped invocation in this candidate.
    serial: Mutex<Option<Instant>>,
}
impl IssueDeliveryAdapter {
    pub(crate) fn new(
        admitted: &AdmittedRun,
        store: Arc<dyn IssuePublicationStore>,
        network: ForgeNetwork,
    ) -> Result<Self, NodeRunnerError> {
        let forge = admitted
            .source
            .as_ref()
            .and_then(crate::source_code_provider::adapters::core::source_forge)
            .ok_or_else(|| failure("issue delivery requires a source forge"))?;
        Ok(Self {
            api: IssueApi::new(&forge, network).map_err(failure)?,
            forge,
            store,
            serial: Mutex::new(None),
        })
    }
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
        let mut allowed = allowed_destinations(&self.forge, destinations.as_deref())?;
        let mut entries = Vec::with_capacity(list.len());
        for (index, value) in list.iter().enumerate() {
            let result = self.prepare_entry(value, &mut allowed, token).await;
            entries.push(result.map_err(|e| failure(format!("issues entry {}: {e}", index + 1)))?);
        }
        Ok(entries)
    }

    async fn prepare_entry(
        &self,
        value: &Value,
        allowed: &mut BTreeMap<String, Destination>,
        token: Option<&str>,
    ) -> Result<(IssueEntry, Destination), NodeRunnerError> {
        if !value.is_object() {
            return Err(failure("issue entry must be an object"));
        }
        let entry: IssueEntry = serde_json::from_value(value.clone())
            .map_err(|_| failure("invalid or unknown issue fields"))?;
        let mut dest = classify(&entry.url, &self.forge)?;
        validate_entry(&entry, &dest)?;
        if let Some(api) = &self.api.boards {
            validate_tags(&entry)?;
            if !allowed.contains_key(&dest.repository) {
                let matched = azure::allowed_project(api, &dest.repository, allowed, token).await?;
                allowed.insert(dest.repository.clone(), matched);
            }
        }
        let scope = allowed
            .get(&dest.repository)
            .ok_or_else(|| failure("URL is outside destinations"))?;
        dest.repository.clone_from(&scope.repository);
        dest.repository_url.clone_from(&scope.repository_url);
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
            let result = self
                .write_entry(EntryWrite {
                    entry,
                    destination,
                    node: invocation.node.reference.node.as_str(),
                    token,
                    control,
                    next_content: &mut guard,
                    label_cache: &mut labels,
                })
                .await;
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
        let create_key = digest(&json!([
            node,
            "issue",
            destination.repository_url,
            entry.title,
            entry.body.as_deref().unwrap_or_default()
        ]));
        let previous = if destination.issue.is_none() {
            self.store
                .lookup(&create_key)
                .await
                .map_err(IssueFailure::unavailable)?
        } else {
            None
        };
        let label_ids = self.label_ids(&mut write).await?;
        let reused = previous.is_some();
        if let Some(url) = previous {
            destination = self.recorded_destination(&url, &destination)?;
        } else if destination.issue.is_none() {
            self.pause(&mut write).await?;
            let response = self.create(&write, &label_ids).await;
            self.content_finished(&mut write);
            let number = response?;
            let url = destination.issue_url(number);
            self.log(control, &url).await?;
            self.store
                .record(&create_key, &url)
                .await
                .map_err(IssueFailure::unavailable)?;
            destination.issue = Some(number);
        }
        let url = destination.issue_url(
            destination
                .issue
                .ok_or_else(|| IssueFailure::unavailable("missing issue number"))?,
        );
        if entry.title.is_none() || reused {
            self.change_labels(&write, &destination, &label_ids).await?;
        }
        let mut positions = BTreeMap::<&str, usize>::new();
        for text in entry.comments.as_deref().unwrap_or_default() {
            let position = positions.entry(text).or_default();
            *position += 1;
            let key = digest(&json!([node, "comment", url, text, *position]));
            if self
                .store
                .lookup(&key)
                .await
                .map_err(IssueFailure::unavailable)?
                .is_some()
            {
                continue;
            }
            self.pause(&mut write).await?;
            let response = self.comment(&write, &destination, text).await;
            self.content_finished(&mut write);
            response?;
            self.log(control, &url).await?;
            self.store
                .record(&key, &url)
                .await
                .map_err(IssueFailure::unavailable)?;
        }
        if entry.close == Some(true) {
            self.close(&write, &destination).await?;
            self.log(control, &url).await?;
        }
        Ok(url)
    }
    async fn create(&self, write: &EntryWrite<'_>, label_ids: &[u64]) -> Result<u64, IssueFailure> {
        if let Some(api) = &self.api.boards {
            return during(
                write.control,
                azure::create(api, write.destination, write.entry, write.credential()),
            )
            .await;
        }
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
        text: &str,
    ) -> Result<(), IssueFailure> {
        if let Some(api) = &self.api.boards {
            return during(write.control, async {
                let id = destination
                    .issue
                    .ok_or(crate::source_code_provider::SourceDeliveryError::Rejected)?;
                let item =
                    azure::work_item(api, &destination.repository, id, write.credential()).await?;
                azure::append_comment(api, &item, text, write.credential())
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
    async fn close(
        &self,
        write: &EntryWrite<'_>,
        destination: &Destination,
    ) -> Result<(), IssueFailure> {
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
        let mut path = self.api.issue_path(destination);
        let add = write.entry.labels.as_deref().unwrap_or_default();
        let remove = write.entry.remove_labels.as_deref().unwrap_or_default();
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
    if destination.issue.is_none() {
        if entry.title.is_none() {
            return Err(failure("repository URL requires title"));
        }
        if entry.remove_labels.is_some() || entry.close.is_some() {
            return Err(failure("removeLabels and close require an issue URL"));
        }
    } else if entry.title.is_some() || entry.body.is_some() {
        return Err(failure("title and body are forbidden on an issue URL"));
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
    let default = if forge.provider.as_str() == AZURE_DEVOPS_PROVIDER_ID {
        let (project, _) = forge
            .repository
            .as_str()
            .split_once('/')
            .ok_or_else(|| failure("expected Azure project/repository identity"))?;
        urls::web_url(&base, &[project])
            .ok_or_else(|| failure("invalid Azure project URL"))?
            .to_string()
    } else {
        format!(
            "{}/{}",
            base.as_str().trim_end_matches('/'),
            forge.repository.as_str()
        )
    };
    values
        .unwrap_or(&[default])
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
#[async_trait]
impl SessionFactory for IssueDeliveryAdapter {
    async fn open(
        &self,
        invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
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
}
#[async_trait]
impl NodeDriver for IssueDeliveryAdapter {
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        if invocation.role != crate::native_v2_runner::NodeRole::Verifier
            || invocation.node.worker.as_str() != ISSUE_DELIVERY_WORKER_REF
            || !matches!(&invocation.response, crate::native_v2_runner::NodeResponseContract::Verifier{output,signals,diagnostic} if Some(output)==issue_result_schema().ok().as_ref() && signals.is_empty() && *diagnostic==openengine_cluster_protocol::PayloadType::Null)
        {
            return Err(NodeRunnerError::InvalidRole);
        }
        self.publish(&invocation, &control).await
    }
}
#[cfg(test)]
mod tests;
