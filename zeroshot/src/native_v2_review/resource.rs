//! The same graph input projection for local execution, direct targets and embedded hosts.
use serde_json::{Map, Value};
use openengine_cluster_protocol::{PayloadType, RecordField, ResolvedSource};
pub use crate::source_code_provider::adapters::core::network::ForgeNetwork as ResourceNetwork;
pub use crate::issue_tracker::installation::{ResourceOrigins, resource_origins};
pub use openengine_cluster_protocol::{PreparedResource, ResourceKind, ResourceRequest};

/// Optional host choices independent of a graph's declared input fields.
#[derive(Clone, Copy, Default)]
pub struct ResourceOptions<'a> {
    /// Resolve the repository issue's default branch or the exact PR comparison.
    pub checkout: bool,
    /// Complete a form with these user inputs. None retains the projection-only CLI behavior.
    pub authored: Option<&'a Value>,
}

/// Verified adapter output. `context` holds native facts shared across graph projections.
pub struct ResourceSnapshot {
    pub url: String,
    pub kind: ResourceKind,
    pub context: Value,
    pub source: Option<ResolvedSource>,
    pub task: Option<String>,
    pub warnings: Vec<String>,
}

fn input_fields(
    input: &PayloadType,
) -> Result<&std::collections::BTreeMap<openengine_cluster_protocol::FieldName, RecordField>, String>
{
    let PayloadType::Record { fields } = input else {
        return Err("resource URLs require a record input".into());
    };
    if !fields
        .keys()
        .any(|name| matches!(name.as_str(), "url" | "context" | "task" | "issueNumber"))
    {
        return Err(
            "resource URLs require an input field named url, context, task or issueNumber".into(),
        );
    }
    for (name, field) in fields {
        let valid = match name.as_str() {
            "url" | "task" | "issueNumber" => field.value_type == PayloadType::String,
            "context" => matches!(field.value_type, PayloadType::Record { .. }),
            _ => true,
        };
        if !valid {
            return Err(format!("incompatible type for resource input field {name}"));
        }
    }
    Ok(fields)
}

pub fn validate_input_schema(input: &PayloadType) -> Result<(), String> {
    input_fields(input).map(|_| ())
}

/// Return the portion of the graph's input record a linked form must collect.
pub fn remaining_input(input: &PayloadType, kind: ResourceKind) -> Result<PayloadType, String> {
    let mut remaining = std::collections::BTreeMap::new();
    for (name, field) in input_fields(input)? {
        match name.as_str() {
            "context" if kind == ResourceKind::Issue => validate_issue_context(&field.value_type)?,
            "issueNumber" if kind == ResourceKind::PullRequest && field.required => {
                return Err("issueNumber requires an issue URL".into());
            }
            "url" | "context" | "issueNumber" => {}
            "task" if kind == ResourceKind::Issue => {}
            _ => {
                remaining.insert(name.clone(), field.clone());
            }
        }
    }
    Ok(PayloadType::Record { fields: remaining })
}

// Issue readers supply an empty review scope and no linked PR issues.
fn validate_issue_context(context: &PayloadType) -> Result<(), String> {
    if let PayloadType::Record { fields } = context {
        for (key, field) in fields {
            let unavailable = match key.as_str() {
                "reviewScope" => field
                    .value_type
                    .validate_value(&serde_json::json!({}))
                    .is_err(),
                "linkedIssues" | "linkedIssuesStatus" => field.required,
                _ => false,
            };
            if unavailable {
                return Err(format!("context.{key} requires a pull request URL"));
            }
        }
    }
    Ok(())
}

fn form_input(
    input: &PayloadType,
    kind: ResourceKind,
    authored: &Value,
) -> Result<Map<String, Value>, String> {
    crate::native_v2_files::inputs::validate_input(&remaining_input(input, kind)?, authored)?;
    authored
        .as_object()
        .cloned()
        .ok_or_else(|| "expected a record input".into())
}

pub(crate) fn field_type<'a>(record: &'a PayloadType, name: &str) -> Option<&'a PayloadType> {
    let PayloadType::Record { fields } = record else {
        return None;
    };
    fields
        .iter()
        .find_map(|(key, field)| (key.as_str() == name).then_some(&field.value_type))
}

/// True only if the graph asks for this native fact inside `context`.
pub fn requests_context(input: &PayloadType, name: &str) -> bool {
    field_type(input, "context")
        .and_then(|context| field_type(context, name))
        .is_some()
}

/// Project closed records and their arrays without including private or undeclared adapter fields.
pub(crate) fn select(value: &Value, schema: &PayloadType) -> Value {
    match (value, schema) {
        (Value::Object(object), PayloadType::Record { fields }) => Value::Object(
            fields
                .iter()
                .filter_map(|(key, field)| {
                    let key = key.as_str();
                    Some((key.to_owned(), select(object.get(key)?, &field.value_type)))
                })
                .collect(),
        ),
        (Value::Array(array), PayloadType::Array { items }) => {
            Value::Array(array.iter().map(|value| select(value, items)).collect())
        }
        _ => value.clone(),
    }
}

impl ResourceSnapshot {
    fn bind_comparison(&mut self) -> Result<(), String> {
        let source = self
            .source
            .as_mut()
            .ok_or("PR comparison requires a resolved source")?;
        let scope = &self.context["reviewScope"];
        let forge = crate::source_code_provider::adapters::core::source_forge(source)
            .ok_or("PR source has no forge")?;
        let destination =
            crate::source_code_provider::adapters::core::comment_destination_for(&self.url, &forge)
                .map_err(|e| e.to_string())?;
        crate::source_code_provider::adapters::core::validate_comment_review_scope(
            &destination,
            scope,
        )
        .map_err(|e| e.to_string())?;
        let field = |name: &str| scope[name].as_str().ok_or("missing PR comparison field");
        if field("baseBranch")? != source.branch.as_str()
            || field("headRevision")? != source.revision.as_str()
            || !same_repository(&forge, field("baseRepository")?, source.repository.as_str())
        {
            return Err("PR comparison differs from resolved source".into());
        }
        source.comparison = Some(openengine_cluster_protocol::SourceComparison {
            url: self.url.clone(),
            base_revision: openengine_cluster_protocol::SourceRevisionId::new(field(
                "baseRevision",
            )?)
            .map_err(|e| e.to_string())?,
            head_repository: openengine_cluster_protocol::SourceRepositoryId::new(field(
                "headRepository",
            )?)
            .map_err(|e| e.to_string())?,
            head_branch: openengine_cluster_protocol::SourceBranchId::new(field("headBranch")?)
                .map_err(|e| e.to_string())?,
        });
        Ok(())
    }

    fn task_text(&self, instruction: Option<&str>) -> Result<String, String> {
        if let Some(text) = &self.task {
            return Ok(text.clone());
        }
        let title = self.context["title"]
            .as_str()
            .ok_or("resource title missing")?;
        let body = self.context["body"]
            .as_str()
            .ok_or("resource body missing")?;
        match self.kind {
            ResourceKind::Issue => crate::issue_tracker::read::github_task(title, body, &self.url),
            ResourceKind::PullRequest => {
                crate::issue_tracker::read::pull_request_task(title, body, &self.url, instruction)
            }
        }
        .map_err(|e| e.to_string())
    }

    pub fn project(self, input: &PayloadType) -> Result<PreparedResource, String> {
        self.project_with(input, ResourceOptions::default())
    }

    pub fn project_with(
        mut self,
        input: &PayloadType,
        options: ResourceOptions<'_>,
    ) -> Result<PreparedResource, String> {
        let fields = input_fields(input)?;
        if self.kind == ResourceKind::PullRequest
            && (options.checkout || requests_context(input, "reviewScope"))
        {
            self.bind_comparison()?;
        }
        let mut projected = match options.authored {
            Some(authored) => form_input(input, self.kind, authored)?,
            None => Map::new(),
        };
        if requests_context(input, "linkedIssues")
            && !requests_context(input, "linkedIssuesStatus")
            && self
                .context
                .get("linkedIssuesStatus")
                .is_some_and(|status| status["status"] != "complete")
        {
            return Err("linked issue requirements are unavailable or incomplete".into());
        }
        for (name, field) in fields {
            let name = name.as_str();
            let value = match name {
                "url" => Value::String(self.url.clone()),
                "context" => select(&self.context, &field.value_type),
                "issueNumber" if self.kind == ResourceKind::Issue => {
                    Value::String(self.url.clone())
                }
                "issueNumber" if field.required => {
                    return Err("issueNumber requires an issue URL".into());
                }
                "task" => {
                    let instruction = projected
                        .get(name)
                        .and_then(Value::as_str)
                        .filter(|text| !text.trim().is_empty());
                    if self.kind == ResourceKind::PullRequest
                        && options.authored.is_some()
                        && instruction.is_none()
                    {
                        if field.required {
                            return Err("pull request task must not be blank".into());
                        }
                        projected.remove(name);
                        continue;
                    }
                    Value::String(self.task_text(instruction)?)
                }
                _ => continue,
            };
            field
                .value_type
                .validate_value(&value)
                .map_err(|error| format!("resource field {name}: {error}"))?;
            projected.insert(name.to_owned(), value);
        }
        Ok(PreparedResource {
            url: self.url,
            kind: self.kind,
            source: self.source,
            warnings: self.warnings,
            initial_input: Value::Object(projected),
        })
    }
}

pub(crate) fn same_repository(
    forge: &openengine_cluster_protocol::SourceForgeIdentity,
    left: &str,
    right: &str,
) -> bool {
    if forge.provider.as_str() == crate::source_code_provider::adapters::core::GITHUB_PROVIDER_ID {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// Normalize a copied resource link before instance selection. API credentials are bound separately.
pub fn resource_url(raw: &str) -> Result<(String, ResourceKind), String> {
    use crate::issue_tracker::{parse_issue_url, IssueUrlError};
    let mut url = crate::issue_tracker::installation::parse_web_url(raw)?;
    // The selectedIssue query on a Jira board identifies the resource itself.
    if url.query_pairs().any(|(key, _)| {
        matches!(
            key.as_ref(),
            "diff_id" | "start_sha" | "version" | "baseVersion" | "iteration" | "baseIteration"
        )
    }) {
        return Err(
            "historical diff or iteration URLs are unsupported; use the pull request URL".into(),
        );
    }
    let parsed_issue = parse_issue_url(raw);
    if let Ok(issue) = &parsed_issue {
        return Ok((issue.url.clone(), ResourceKind::Issue));
    }
    url.set_fragment(None);
    if parsed_issue == Err(IssueUrlError::JiraCustomDomain) {
        // Preserve a board's selectedIssue until its named alias has been authorized.
        return Ok((url.to_string(), ResourceKind::Issue));
    }
    url.set_query(None);
    let segments: Vec<_> = url.path().trim_matches('/').split('/').collect();
    let mut parts = segments.as_slice();
    if matches!(
        parts.last(),
        Some(&("files" | "diffs" | "commits" | "changes" | "checks" | "overview" | "updates"))
    ) {
        parts = &parts[..parts.len() - 1];
    }
    let host = url.host_str().ok_or("resource URL has no host")?;
    let (id, kind) = match parts {
        _ if host == "linear.app" || host.ends_with(".atlassian.net") => {
            return Err("expected a tracker issue URL".into());
        }
        _ if host == "github.com" && !matches!(parts, [_, _, "pull", _]) => {
            return Err("expected a GitHub issue or PR URL".into());
        }
        [
            _,
            _,
            ..,
            "pull" | "pulls" | "pullrequest" | "merge_requests",
            id,
        ] => (*id, ResourceKind::PullRequest),
        [_, .., "_workitems", "edit", id] => (*id, ResourceKind::Issue),
        _ => {
            return Err(
                "expected a forge issue, pull request, Jira Cloud or Linear issue URL".into(),
            );
        }
    };
    if !id
        .parse::<u64>()
        .is_ok_and(|n| n > 0 && n.to_string() == id)
    {
        return Err("resource ID must be a positive decimal integer".into());
    }
    let path = parts.join("/");
    url.set_path(&path);
    Ok((url.to_string(), kind))
}

impl From<crate::issue_tracker::read::IssueTask> for ResourceSnapshot {
    fn from(task: crate::issue_tracker::read::IssueTask) -> Self {
        Self {
            url: task.url,
            kind: ResourceKind::Issue,
            source: None,
            task: Some(task.text),
            warnings: task.warnings,
            context: serde_json::json!({"title":task.title,"body":task.body,"reviewScope":{},"discussion":task.discussion}),
        }
    }
}

/// Resolve with one host-selected connection. The installation and network configuration come
/// from the connection owner. A URL in graph input cannot redirect its credentials.
pub async fn resolve_connection(
    request: &ResourceRequest,
    connection: &openengine_cluster_protocol::StaticConnectionValues,
    network: &ResourceNetwork,
) -> Result<PreparedResource, String> {
    resolve_connection_with(request, connection, network, ResourceOptions::default()).await
}

/// Resolve an embedded host's checkout and task alongside the declared input projection.
pub async fn resolve_connection_with(
    request: &ResourceRequest,
    connection: &openengine_cluster_protocol::StaticConnectionValues,
    network: &ResourceNetwork,
    options: ResourceOptions<'_>,
) -> Result<PreparedResource, String> {
    input_fields(&request.input)?;
    let get = |name: &str| {
        connection
            .as_map()
            .iter()
            .find_map(|(field, value)| (field.as_str() == name).then_some(value.as_str()))
    };
    let installation = crate::issue_tracker::installation::ResourceConnection::from_fields(get)?;
    let base = &installation.base;
    let (url, _) = resource_url(&installation.canonical_url(&request.url)?)?;
    let request = ResourceRequest {
        url,
        ..request.clone()
    };
    let issue = crate::issue_tracker::parse_issue_url(&request.url).ok();
    let provider = installation.provider.as_str();
    let snapshot = if let Some(issue) = issue.filter(|r| {
        matches!(
            r.tracker,
            crate::issue_tracker::IssueTracker::Jira | crate::issue_tracker::IssueTracker::Linear
        )
    }) {
        let expected = match issue.tracker {
            crate::issue_tracker::IssueTracker::Jira => "tracker.jira",
            _ => "tracker.linear",
        };
        if provider != expected {
            return Err("read connection provider differs from tracker URL".into());
        }
        if issue.site != base.as_str() {
            return Err("tracker workspace or site differs from the read connection".into());
        }
        if request.branch.is_some() || request.revision.is_some() {
            return Err(
                "tracker issues do not identify a Git repository for a branch or revision".into(),
            );
        }
        crate::issue_tracker::read::read_task_with_network(
            &issue,
            &|k| get(k).map(std::ffi::OsString::from),
            network,
        )
        .await
        .map_err(|e| e.to_string())?
        .into()
    } else {
        let field = crate::source_code_provider::adapters::core::forge_credential_field(provider)
            .map_err(|e| e.to_string())?
            .ok_or("unsupported forge resource provider")?;
        let token = get(field).ok_or_else(|| format!("forge read connection requires {field}"))?;
        super::forge::read_with_checkout(
            (&request, options.checkout),
            provider,
            base,
            (token, network),
        )
        .await?
    };
    snapshot.project_with(&request.input, options)
}

#[cfg(test)]
mod tests;
