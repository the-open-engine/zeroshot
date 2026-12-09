use serde_json::{Value, json};
use super::*;
const ISSUE: &str = "id number identifier url team{id key}";
const COMMENT: &str = "id body createdAt user{id} externalUser{id} issue{identifier url}";
impl TrackerApi {
    async fn graph(
        &self,
        query: &str,
        variables: Value,
        cred: Credential<'_>,
    ) -> Result<Value, Error> {
        let req = self
            .http
            .post(read::linear::ENDPOINT)
            .header(reqwest::header::AUTHORIZATION, cred.expose())
            .json(&json!({"query":query,"variables":variables}));
        let mut envelope = request(req, "Linear").await?;
        if let Some(err) = envelope["errors"].as_array().and_then(|a| a.first()) {
            let code = err["extensions"]["code"].as_str();
            let status = match code {
                Some("AUTHENTICATION_ERROR") => Some(401),
                Some("FORBIDDEN") => Some(403),
                Some("RATELIMITED") => Some(429),
                Some(
                    "INPUT_ERROR"
                    | "INVALID_INPUT"
                    | "BAD_USER_INPUT"
                    | "GRAPHQL_VALIDATION_FAILED",
                ) => Some(400),
                _ => None,
            };
            return Err(Error::api(status, "Linear rejected the GraphQL request"));
        }
        if !envelope["data"].is_object() {
            return Err(Error::Rejected);
        }
        Ok(envelope["data"].take())
    }
    fn workspace(&self, v: &Value) -> Result<(), Error> {
        (self.site.strip_prefix("https://linear.app/") == v["organization"]["urlKey"].as_str())
            .then_some(())
            .ok_or_else(|| Error::identity("LINEAR_API_KEY belongs to another workspace"))
    }
    pub(super) async fn linear_actor(&self, cred: Credential<'_>) -> Result<String, Error> {
        let v = self
            .graph("{organization{urlKey} viewer{id active}}", json!({}), cred)
            .await?;
        self.workspace(&v)?;
        if v["viewer"]["active"] != true {
            return Err(Error::Rejected);
        }
        text(&v["viewer"], "id").map(str::to_owned)
    }
    fn require_linear_issue(&self, v: &Value, key: &str) -> Result<(), Error> {
        let issue = parse_issue_url(text(v, "url")?).map_err(|_| Error::Rejected)?;
        if issue.site != self.site || issue.key != key || v["identifier"] != key {
            return Err(Error::identity("Linear issue changed workspace or key"));
        }
        Ok(())
    }
    async fn linear_issue(&self, key: &str, cred: Credential<'_>) -> Result<Value, Error> {
        let mut v = self
            .graph(
                &format!("query($id:String!){{issue(id:$id){{{ISSUE} state{{type}}}}}}"),
                json!({"id":key}),
                cred,
            )
            .await?;
        self.require_linear_issue(&v["issue"], key)?;
        Ok(v["issue"].take())
    }
    async fn label_ids(
        &self,
        team: &str,
        names: &[String],
        cred: Credential<'_>,
    ) -> Result<Vec<String>, Error> {
        if names.is_empty() {
            return Ok(vec![]);
        }
        let filter =
            json!({"name":{"in":names},"or":[{"team":{"id":{"eq":team}}},{"team":{"null":true}}]});
        let query = "query($f:IssueLabelFilter!) {issueLabels(filter:$f, first:201) {
            nodes{id name team{id}} pageInfo{hasNextPage}}}";
        let data = self.graph(query, json!({"f":filter}), cred).await?;
        let page = &data["issueLabels"];
        if page["pageInfo"]["hasNextPage"] != false {
            return Err(Error::identity("Linear label lookup exceeds its bound"));
        }
        let items = page["nodes"].as_array().ok_or(Error::Rejected)?;
        names
            .iter()
            .map(|name| {
                let mut matches = items.iter().filter(|v| {
                    v["name"] == *name && (v["team"].is_null() || v["team"]["id"] == team)
                });
                let label = matches
                    .next()
                    .filter(|_| matches.next().is_none())
                    .ok_or_else(|| {
                        Error::api(
                            Some(422),
                            format!("Linear label is missing or ambiguous: {name}"),
                        )
                    })?;
                Ok(text(label, "id")?.to_owned())
            })
            .collect()
    }
    pub(super) async fn linear_create(
        &self,
        project: &str,
        (entry, attempt): (&IssueEntry, IssueAttempt<'_>),
        cred: Credential<'_>,
    ) -> Result<u64, Error> {
        let data = self
            .graph(
                "query($id:String!){organization{urlKey} team(id:$id){id key}}",
                json!({"id":project}),
                cred,
            )
            .await?;
        self.workspace(&data)?;
        let team = &data["team"];
        if team["key"] != project {
            return Err(Error::Rejected);
        }
        let team_id = text(team, "id")?;
        let labels = self
            .label_ids(team_id, entry.labels.as_deref().unwrap_or_default(), cred)
            .await?;
        let operation = attempt.operation;
        let input = json!({"id":operation,"teamId":team_id,"title":entry.title,"description":entry.body,"labelIds":labels});
        let mutation = format!(
            "mutation($input:IssueCreateInput!){{issueCreate(input:$input){{success issue{{{ISSUE}}}}}}}"
        );
        attempt.reserve.await?;
        let v = self.graph(&mutation, json!({"input":input}), cred).await?;
        let issue = result(&v, "issueCreate", "issue")?;
        if issue["team"]["id"] != team_id {
            return Err(Error::Rejected);
        }
        self.created_number(issue, project, operation)
    }
    fn created_number(&self, issue: &Value, project: &str, operation: &str) -> Result<u64, Error> {
        let n = issue["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or(Error::Rejected)?;
        self.require_linear_issue(issue, &format!("{project}-{n}"))?;
        if issue["id"] != operation || issue["team"]["key"] != project {
            return Err(Error::Rejected);
        }
        Ok(n)
    }
    pub(super) async fn linear_recover_create(
        &self,
        project: &str,
        request: (&IssueEntry, &str, &str),
        cred: Credential<'_>,
    ) -> Result<u64, Error> {
        let (entry, operation, actor) = request;
        let query = format!(
            "query($id:String!){{viewer{{id active}} organization{{urlKey}} issue(id:$id){{{ISSUE} creator{{id}} title description}}}}"
        );
        let data = self.graph(&query, json!({"id":operation}), cred).await?;
        self.workspace(&data)?;
        let issue = &data["issue"];
        let n = self.created_number(issue, project, operation)?;
        if data["viewer"]["active"] != true
            || text(&data["viewer"], "id")? != actor
            || text(&issue["creator"], "id")? != actor
            || issue["title"].as_str() != entry.title.as_deref()
            || issue["description"].as_str().unwrap_or_default()
                != entry.body.as_deref().unwrap_or_default()
        {
            return Err(Error::Rejected);
        }
        Ok(n)
    }
    pub(super) async fn linear_update(
        &self,
        key: &str,
        change: (&IssueEntry, bool),
        cred: Credential<'_>,
    ) -> Result<(), Error> {
        let (entry, edit) = change;
        let issue = self.linear_issue(key, cred).await?;
        let team = text(&issue["team"], "id")?;
        let mut input = json!({});
        if edit && let Some(v) = &entry.title {
            input["title"] = json!(v);
        }
        if edit && let Some(v) = &entry.body {
            input["description"] = json!(v);
        }
        for (field, labels) in [
            ("addedLabelIds", &entry.labels),
            ("removedLabelIds", &entry.remove_labels),
        ] {
            if let Some(labels) = labels {
                input[field] = json!(self.label_ids(team, labels, cred).await?);
            }
        }
        self.change_issue(&issue, input, cred).await
    }
    pub(super) async fn linear_close(&self, key: &str, cred: Credential<'_>) -> Result<(), Error> {
        let issue = self.linear_issue(key, cred).await?;
        if issue["state"]["type"] == "completed" {
            return Ok(());
        }
        let vars = json!({"id":text(&issue["team"],"id")?});
        let query = r#"query($id:String!) {team(id:$id) {
            states(first:250, filter:{type:{eq:"completed"}}) {nodes{id name} pageInfo{hasNextPage}}}}"#;
        let data = self.graph(query, vars, cred).await?;
        let states = &data["team"]["states"];
        if states["pageInfo"]["hasNextPage"] != false {
            return Err(Error::Rejected);
        }
        let Backend::Linear(configured) = &self.backend else {
            return Err(Error::Rejected);
        };
        let state = select(
            states["nodes"].as_array().ok_or(Error::Rejected)?.iter(),
            configured.as_deref(),
            "LINEAR_DONE_STATE",
        )?;
        self.change_issue(&issue, json!({"stateId":text(state,"id")?}), cred)
            .await
    }
    async fn change_issue(
        &self,
        issue: &Value,
        input: Value,
        cred: Credential<'_>,
    ) -> Result<(), Error> {
        let vars = json!({"id":text(issue,"id")?,"input":input});
        let mutation = format!(
            "mutation($id:String!,$input:IssueUpdateInput!){{issueUpdate(id:$id,input:$input){{success issue{{{ISSUE}}}}}}}"
        );
        let v = self.graph(&mutation, vars, cred).await?;
        let changed = result(&v, "issueUpdate", "issue")?;
        if changed["id"] != issue["id"] {
            return Err(Error::Rejected);
        }
        self.require_linear_issue(changed, text(issue, "identifier")?)
    }
    pub(super) async fn linear_notes(
        &self,
        dest: &SourceCommentDestination,
        op: NoteOp<'_>,
        cred: Credential<'_>,
    ) -> Result<SourceCommentPage, Error> {
        let key = self.require(dest)?.key;
        let (notes, has_more) = match op {
            NoteOp::Create(body, attempt) => {
                let issue = self.linear_issue(&key, cred).await?;
                let mut input = json!({"issueId":text(&issue,"id")?,"body":body});
                let operation = attempt.as_ref().map(|a| a.operation);
                let mutation = format!(
                    "mutation($input:CommentCreateInput!){{commentCreate(input:$input){{success comment{{{COMMENT}}}}}}}"
                );
                if let Some(attempt) = attempt {
                    input["id"] = json!(attempt.operation);
                    attempt.reserve.await?;
                }
                let v = self.graph(&mutation, json!({"input":input}), cred).await?;
                let note = result(&v, "commentCreate", "comment")?;
                if operation.is_some_and(|id| note["id"] != id) {
                    return Err(Error::Rejected);
                }
                (vec![note.clone()], false)
            }
            NoteOp::Get(id) => {
                let mut v = self
                    .graph(
                        &format!("query($id:String!){{comment(id:$id){{{COMMENT}}}}}"),
                        json!({"id":id}),
                        cred,
                    )
                    .await?;
                (vec![v["comment"].take()], false)
            }
            NoteOp::List(page) => self.linear_page(&key, page, cred).await?,
        };
        let mut comments = Vec::new();
        for n in notes {
            self.require_linear_issue(&n["issue"], &key)?;
            let Some(author) = n["user"]["id"].as_str() else {
                continue;
            };
            if n["externalUser"].is_null() {
                comments.push(note(
                    dest,
                    text(&n, "id")?,
                    (author, n["createdAt"].as_str()),
                    n["body"].as_str().ok_or(Error::Rejected)?.to_owned(),
                )?);
            }
        }
        Ok(SourceCommentPage { comments, has_more })
    }
    async fn linear_page(
        &self,
        key: &str,
        page: u32,
        cred: Credential<'_>,
    ) -> Result<(Vec<Value>, bool), Error> {
        if page != 1 {
            return Ok((vec![], false));
        }
        let query = format!(
            "query($id:String!,$after:String){{issue(id:$id){{identifier url comments(first:50,after:$after,orderBy:createdAt){{nodes{{{COMMENT}}} pageInfo{{hasNextPage endCursor}}}}}}}}"
        );
        let mut after = Value::Null;
        let mut notes = Vec::new();
        let mut bytes = 0;
        for _ in 0..100 {
            let mut v = self
                .graph(&query, json!({"id":key,"after":after}), cred)
                .await?;
            self.require_linear_issue(&v["issue"], key)?;
            let conn = &mut v["issue"]["comments"];
            let page = conn["nodes"]
                .as_array_mut()
                .map(std::mem::take)
                .ok_or(Error::Rejected)?;
            bytes += page
                .iter()
                .map(|v| v["body"].as_str().map_or(0, str::len))
                .sum::<usize>();
            if bytes > 8 * 1024 * 1024 {
                return Err(Error::identity("Linear comments exceed 8 MiB"));
            }
            notes.extend(page);
            if !conn["pageInfo"]["hasNextPage"]
                .as_bool()
                .ok_or(Error::Rejected)?
            {
                return Ok((notes, false));
            }
            let next = text(&conn["pageInfo"], "endCursor")?;
            if next.len() > 256 || after == next {
                return Err(Error::Rejected);
            }
            after = json!(next);
        }
        Err(Error::identity(
            "Linear comment inventory exceeds 100 pages",
        ))
    }
}
fn result<'a>(v: &'a Value, mutation: &str, node: &str) -> Result<&'a Value, Error> {
    (v[mutation]["success"] == true && v[mutation][node].is_object())
        .then_some(&v[mutation][node])
        .ok_or(Error::Rejected)
}
