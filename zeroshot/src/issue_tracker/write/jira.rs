use reqwest::Method;
use serde_json::{json, Value};
use super::*;

const PUBLICATION: &str = "zeroshot.publication";

pub(super) struct Jira {
    endpoint: String,
    email: String,
    tenant: read::jira::Tenant,
    verified: tokio::sync::OnceCell<()>,
    issue_type: Option<String>,
    create_fields: serde_json::Map<String, Value>,
    transition: Option<String>,
    transition_fields: serde_json::Map<String, Value>,
}
impl Jira {
    pub(super) fn new<'a>(
        site: &str,
        field: &dyn Fn(&str) -> Option<&'a str>,
    ) -> Result<Self, Error> {
        let email = field("JIRA_EMAIL");
        let cloud = field("JIRA_CLOUD_ID");
        let fields = |name: &str| -> Result<serde_json::Map<String, Value>, Error> {
            let Some(v) = field(name) else {
                return Ok(Default::default());
            };
            if v.len() > 64 * 1024 {
                return Err(Error::identity(format!("{name} exceeds 64 KiB")));
            }
            serde_json::from_str(v).map_err(|_| {
                Error::identity(format!(
                    "{name} must be a JSON object keyed by Jira field IDs"
                ))
            })
        };
        let email = email
            .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
            .ok_or_else(|| Error::identity("Jira writes require JIRA_EMAIL"))?
            .to_owned();
        let (endpoint, tenant) =
            read::jira::endpoint(site, cloud).map_err(|e| Error::identity(e.to_string()))?;
        Ok(Self {
            endpoint,
            email,
            tenant,
            verified: Default::default(),
            issue_type: field("JIRA_ISSUE_TYPE").map(str::to_owned),
            create_fields: fields("JIRA_CREATE_FIELDS")?,
            transition: field("JIRA_DONE_TRANSITION").map(str::to_owned),
            transition_fields: fields("JIRA_TRANSITION_FIELDS")?,
        })
    }
}
impl TrackerApi {
    async fn jira(
        &self,
        action: (Method, Option<Value>),
        path: &str,
        cred: Credential<'_>,
    ) -> Result<Value, Error> {
        let (method, body) = action;
        let Backend::Jira(j) = &self.backend else {
            return Err(Error::Rejected);
        };
        if let Some((tenant, cloud)) = &j.tenant {
            j.verified
                .get_or_try_init(|| async {
                    read::jira::verify_tenant(&self.http, tenant, cloud, &self.site)
                        .await
                        .map_err(|e| Error::identity(e.to_string()))
                })
                .await?;
        }
        let mut request = self
            .http
            .request(method, format!("{}/rest/api/3/{path}", j.endpoint))
            .basic_auth(&j.email, Some(cred.expose()));
        if let Some(body) = body {
            request = request.json(&body);
        }
        super::request(request, "Jira").await
    }
    fn jira_options(&self) -> Result<&Jira, Error> {
        match &self.backend {
            Backend::Jira(j) => Ok(j),
            _ => Err(Error::Rejected),
        }
    }
    async fn jira_create_fields(
        &self,
        project: &str,
        ty: &str,
        form: (&Value, Credential<'_>),
    ) -> Result<(), Error> {
        let (fields, cred) = form;
        let mut start = 0;
        for _ in 0..100 {
            let path = format!(
                "issue/createmeta/{project}/issuetypes/{ty}?startAt={start}&maxResults=100"
            );
            let metadata = self.jira((Method::GET, None), &path, cred).await?;
            let page = metadata["fields"].as_array().ok_or(Error::Rejected)?;
            if metadata["startAt"].as_u64() != Some(start) {
                return Err(Error::Rejected);
            }
            for field in page {
                let id = text(field, "fieldId")?;
                if field["required"] == true
                    && field["hasDefaultValue"] != true
                    && fields[id].is_null()
                {
                    return Err(Error::api(
                        Some(422),
                        format!("required Jira field {id} is missing from JIRA_CREATE_FIELDS"),
                    ));
                }
            }
            start += page.len() as u64;
            if start >= metadata["total"].as_u64().ok_or(Error::Rejected)? {
                return Ok(());
            }
            if page.is_empty() {
                break;
            }
        }
        Err(Error::identity(
            "Jira create metadata exceeded its page bound",
        ))
    }
    pub(super) async fn jira_actor(&self, cred: Credential<'_>) -> Result<String, Error> {
        let user = self.jira((Method::GET, None), "myself", cred).await?;
        if user["active"] != true {
            return Err(Error::Rejected);
        }
        text(&user, "accountId").map(str::to_owned)
    }
    async fn jira_issue(&self, key: &str, cred: Credential<'_>) -> Result<Value, Error> {
        let v = self
            .jira(
                (Method::GET, None),
                &format!("issue/{key}?fields=status,project"),
                cred,
            )
            .await?;
        if v["key"] != key
            || key.split_once('-').map(|p| p.0) != v["fields"]["project"]["key"].as_str()
        {
            return Err(Error::identity(
                "Jira issue moved outside its bound destination",
            ));
        }
        if super::super::canonical_number(text(&v, "id")?).is_none() {
            return Err(Error::Rejected);
        }
        Ok(v)
    }
    pub(super) async fn jira_create(
        &self,
        project: &str,
        (entry, attempt): (&IssueEntry, IssueAttempt<'_>),
        cred: Credential<'_>,
    ) -> Result<u64, Error> {
        let v = self
            .jira((Method::GET, None), &format!("project/{project}"), cred)
            .await?;
        if v["key"] != project {
            return Err(Error::identity("Jira project key changed"));
        }
        let types = v["issueTypes"].as_array().ok_or(Error::Rejected)?;
        let ordinary = || {
            types
                .iter()
                .filter(|t| t["hierarchyLevel"] == 0 && t["subtask"] == false)
        };
        let options = self.jira_options()?;
        let ty = match options.issue_type.as_deref() {
            Some(configured) => select(ordinary(), Some(configured), "JIRA_ISSUE_TYPE")?,
            None => ordinary()
                .find(|t| t["name"] == "Task")
                .map(Ok)
                .unwrap_or_else(|| select(ordinary(), None, "JIRA_ISSUE_TYPE"))?,
        };
        let mut fields = json!({
            "project": {"id": text(&v, "id")?},
            "issuetype": {"id": text(ty, "id")?},
            "summary": entry.title,
            "labels": entry.labels.as_deref().unwrap_or_default(),
        });
        if let Some(body) = &entry.body {
            fields["description"] = document(body);
        }
        for (k, v) in &options.create_fields {
            if ["summary", "description", "labels", "project", "issuetype"].contains(&k.as_str()) {
                return Err(Error::identity(
                    "JIRA_CREATE_FIELDS conflicts with a portable issue or destination field",
                ));
            }
            fields[k] = v.clone();
        }
        self.jira_create_fields(project, text(ty, "id")?, (&fields, cred))
            .await?;
        let operation = attempt.operation;
        attempt.reserve.await?;
        let result = self
            .jira(
                (Method::POST, Some(json!({"fields":fields,"properties":[{"key":PUBLICATION,"value":{"operation":operation}}]}))),
                "issue",
                cred,
            )
            .await?;
        let (returned, n) = text(&result, "key")?
            .rsplit_once('-')
            .ok_or(Error::Rejected)?;
        if returned != project {
            return Err(Error::Rejected);
        }
        super::super::canonical_number(n).ok_or(Error::Rejected)
    }
    pub(super) async fn jira_recover_create(
        &self,
        project: &str,
        request: (&IssueEntry, &str, &str),
        cred: Credential<'_>,
    ) -> Result<u64, Error> {
        let (entry, operation, actor) = request;
        if self.jira_actor(cred).await? != actor {
            return Err(Error::Rejected);
        }
        let mut query = json!({"jql":format!("project = \"{project}\" AND creator = currentUser() ORDER BY created DESC"),"fields":["project","creator","summary","description"],"properties":[PUBLICATION],"maxResults":100});
        let mut found = None;
        for _ in 0..100 {
            let page = self
                .jira((Method::POST, Some(query.clone())), "search/jql", cred)
                .await?;
            for issue in page["issues"].as_array().ok_or(Error::Rejected)? {
                if issue["properties"][PUBLICATION]["operation"] != operation {
                    continue;
                }
                let (prefix, number) = text(issue, "key")?
                    .rsplit_once('-')
                    .ok_or(Error::Rejected)?;
                let fields = &issue["fields"];
                let body = match &fields["description"] {
                    Value::Null => String::new(),
                    document => exact_text(document).ok_or(Error::Rejected)?,
                };
                if found.is_some()
                    || prefix != project
                    || fields["project"]["key"] != project
                    || fields["creator"]["accountId"] != actor
                    || fields["summary"].as_str() != entry.title.as_deref()
                    || body != entry.body.as_deref().unwrap_or_default()
                {
                    return Err(Error::Rejected);
                }
                found = Some(super::super::canonical_number(number).ok_or(Error::Rejected)?);
            }
            if page["isLast"] == true {
                return found.ok_or(Error::Rejected);
            }
            query["nextPageToken"] = json!(text(&page, "nextPageToken")?);
        }
        Err(Error::identity(
            "Jira issue reconciliation exceeds its page bound",
        ))
    }
    pub(super) async fn jira_recover_note(
        &self,
        dest: &SourceCommentDestination,
        operation: &str,
        cred: Credential<'_>,
    ) -> Result<SourceComment, Error> {
        let issue = self.jira_issue(&self.require(dest)?.key, cred).await?;
        let id = text(&issue, "id")?;
        let mut candidate = None;
        let mut start = 0u64;
        for _ in 0..100 {
            let path =
                format!("issue/{id}/comment?startAt={start}&maxResults=100&expand=properties");
            let page = self.jira((Method::GET, None), &path, cred).await?;
            if page["startAt"].as_u64() != Some(start) {
                return Err(Error::Rejected);
            }
            let notes = page["comments"].as_array().ok_or(Error::Rejected)?;
            for note in notes {
                if note["properties"].as_array().is_some_and(|props| {
                    props
                        .iter()
                        .any(|p| p["key"] == PUBLICATION && p["value"]["operation"] == operation)
                }) && candidate.replace(text(note, "id")?.to_owned()).is_some()
                {
                    return Err(Error::Rejected);
                }
            }
            start += notes.len() as u64;
            if start >= page["total"].as_u64().ok_or(Error::Rejected)? {
                return self
                    .get_comment(dest, &candidate.ok_or(Error::Rejected)?, cred)
                    .await;
            }
            if notes.is_empty() {
                return Err(Error::Rejected);
            }
        }
        Err(Error::identity(
            "Jira comment reconciliation exceeds its page bound",
        ))
    }
    pub(super) async fn jira_update(
        &self,
        key: &str,
        change: (&IssueEntry, bool),
        cred: Credential<'_>,
    ) -> Result<(), Error> {
        let (entry, edit) = change;
        let mut fields = json!({});
        if edit && let Some(v) = &entry.title {
            fields["summary"] = json!(v);
        }
        if edit && let Some(v) = &entry.body {
            fields["description"] = document(v);
        }
        let mut body = json!({"fields":fields});
        let add = entry.labels.iter().flatten().map(|v| json!({"add":v}));
        let remove = entry
            .remove_labels
            .iter()
            .flatten()
            .map(|v| json!({"remove":v}));
        let labels: Vec<_> = add.chain(remove).collect();
        if !labels.is_empty() {
            body["update"] = json!({"labels":labels});
        }
        let issue = self.jira_issue(key, cred).await?;
        let id = text(&issue, "id")?;
        self.jira((Method::PUT, Some(body)), &format!("issue/{id}"), cred)
            .await
            .map(|_| ())
    }
    pub(super) async fn jira_close(&self, key: &str, cred: Credential<'_>) -> Result<(), Error> {
        let issue = self.jira_issue(key, cred).await?;
        if issue["fields"]["status"]["statusCategory"]["key"] == "done" {
            return Ok(());
        }
        let path = format!("issue/{}/transitions", text(&issue, "id")?);
        let result = self.jira((Method::GET, None), &path, cred).await?;
        let opts = self.jira_options()?;
        let done = result["transitions"]
            .as_array()
            .ok_or(Error::Rejected)?
            .iter()
            .filter(|v| v["to"]["statusCategory"]["key"] == "done");
        let choice = select(done, opts.transition.as_deref(), "JIRA_DONE_TRANSITION")?;
        self.jira(
            (
                Method::POST,
                Some(
                    json!({"transition":{"id":text(choice,"id")?},"fields":opts.transition_fields}),
                ),
            ),
            &path,
            cred,
        )
        .await
        .map(|_| ())
    }
    pub(super) async fn jira_notes(
        &self,
        dest: &SourceCommentDestination,
        op: NoteOp<'_>,
        cred: Credential<'_>,
    ) -> Result<SourceCommentPage, Error> {
        let issue = self.jira_issue(&self.require(dest)?.key, cred).await?;
        let path = format!("issue/{}/comment", text(&issue, "id")?);
        let (values, has_more) = match op {
            NoteOp::Create(body, attempt) => {
                let mut payload = json!({"body":document(body)});
                if let Some(attempt) = attempt {
                    payload["properties"] =
                        json!([{"key":PUBLICATION,"value":{"operation":attempt.operation}}]);
                    attempt.reserve.await?;
                }
                (
                    vec![
                        self.jira((Method::POST, Some(payload)), &path, cred)
                            .await?,
                    ],
                    false,
                )
            }
            NoteOp::Get(id) => (
                vec![
                    self.jira((Method::GET, None), &format!("{path}/{id}"), cred)
                        .await?,
                ],
                false,
            ),
            NoteOp::List(page) => {
                let start = (page - 1) * 50;
                let path = format!("{path}?startAt={start}&maxResults=50&orderBy=created");
                let mut v = self.jira((Method::GET, None), &path, cred).await?;
                let items = v["comments"]
                    .as_array_mut()
                    .map(std::mem::take)
                    .ok_or(Error::Rejected)?;
                if v["startAt"].as_u64() != Some(u64::from(start)) {
                    return Err(Error::Rejected);
                }
                let more = u64::from(start) + (items.len() as u64)
                    < v["total"].as_u64().ok_or(Error::Rejected)?;
                if more && items.len() != 50 {
                    return Err(Error::identity("Jira returned an incomplete comment page"));
                }
                (items, more)
            }
        };
        let comments = values
            .iter()
            .map(|v| {
                let author = text(&v["author"], "accountId")?;
                // A Jira administrator can edit another account's comment. That edit cannot prove our publication.
                if v["updateAuthor"]["accountId"]
                    .as_str()
                    .is_some_and(|editor| editor != author)
                {
                    return Ok(None);
                }

                let body =
                    exact_text(&v["body"]).unwrap_or_else(|| read::adf::to_markdown(&v["body"]));
                note(dest, text(v, "id")?, (author, v["created"].as_str()), body).map(Some)
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect();
        Ok(SourceCommentPage { comments, has_more })
    }
}
/// Plain text stays literal, including publication markers. Hard breaks preserve original lines.
fn document(body: &str) -> Value {
    let mut nodes = Vec::new();
    for (i, line) in body.split('\n').enumerate() {
        if i > 0 {
            nodes.push(json!({"type":"hardBreak"}));
        }
        if !line.is_empty() {
            nodes.push(json!({"type":"text","text":line}));
        }
    }
    json!({"version":1,"type":"doc","content":[{"type":"paragraph","content":nodes}]})
}
fn exact_text(body: &Value) -> Option<String> {
    let [p] = body["content"].as_array()?.as_slice() else {
        return None;
    };
    if p["type"] != "paragraph" {
        return None;
    }
    let mut s = String::new();
    for node in p["content"].as_array()? {
        match node["type"].as_str()? {
            "hardBreak" => s.push('\n'),
            "text" if node.get("marks").is_none() => s.push_str(node["text"].as_str()?),
            _ => return None,
        }
    }
    Some(s)
}
