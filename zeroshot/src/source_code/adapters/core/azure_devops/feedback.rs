//! Azure's thread PATCH has no version precondition. Retain the intended reply before its POST,
//! then verify the substantive thread both before and after resolution, reopening raced changes.
use std::{collections::BTreeMap, sync::Arc};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use super::{
    comments::{Note, Thread, threads_path, valid_actor},
    review::id as number,
    *,
};
use super::super::review_responses::{checkpoint, hash, reply_body, response_hash, unique_reply};

type Error = SourceDeliveryError;
#[derive(Clone, Debug, Default)]
pub(super) struct Resolutions(Arc<tokio::sync::Mutex<Vec<Attempt>>>);
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    repository: String,
    pr: String,
    source: String,
    target: String,
    thread: String,
    version: String,
    response_hash: String,
    author: String,
    body_hash: String,
    reply: Option<u64>,
    retired: bool,
}
impl Attempt {
    fn matches(&self, pr: &SourceReviewReceipt) -> bool {
        self.repository == pr.repository
            && self.pr == pr.review_id
            && self.source == pr.head_branch
            && self.target == pr.target_branch
    }
    fn owns(&self, thread: u64, note: &Note) -> bool {
        self.thread == thread.to_string()
            && self.reply == Some(note.id)
            && self.author == note.author.id
            && note.text().is_some_and(|b| hash(b) == self.body_hash)
    }
}
impl Resolutions {
    pub(super) async fn checkpoint(&self) -> Result<Option<Value>, Error> {
        checkpoint(&*self.0.lock().await).map(Some)
    }
    pub(super) async fn restore(&self, state: Value) -> Result<(), Error> {
        checkpoint(&state)?;
        *self.0.lock().await = serde_json::from_value(state).map_err(|_| Error::Rejected)?;
        Ok(())
    }
}

fn version(thread: &Thread, ignored: Option<u64>) -> Result<String, Error> {
    let mut notes: Vec<_> = thread
        .comments
        .iter()
        .filter(|n| n.text().is_some() && Some(n.id) != ignored)
        .collect();
    notes.sort_by_key(|n| n.id);
    if notes.windows(2).any(|p| p[0].id == p[1].id)
        || notes
            .iter()
            .any(|n| n.id == 0 || !valid_actor(&n.author.id))
    {
        return Err(Error::Rejected);
    }
    Ok(hash(
        &serde_json::to_string(&(&thread.thread_context, notes)).map_err(|_| Error::Rejected)?,
    ))
}
fn open(thread: &Thread) -> Result<bool, Error> {
    match thread.status.as_deref() {
        Some("active" | "pending") => Ok(!thread.is_deleted),
        None | Some("unknown" | "closed" | "fixed" | "wontFix" | "byDesign") => Ok(false),
        _ => Err(Error::Rejected),
    }
}
struct Permissions<'a> {
    authority: &'a AzureDevOpsAuthority,
    repo: review::Repository,
    cred: SourceDeliveryCredential<'a>,
    actor: String,
    cache: BTreeMap<String, bool>,
}
impl<'a> Permissions<'a> {
    async fn new(
        a: &'a AzureDevOpsAuthority,
        pr: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'a>,
    ) -> Result<Self, Error> {
        Ok(Self {
            authority: a,
            repo: a.pull(pr, cred).await?.repository,
            cred,
            actor: a.actor(cred).await?,
            cache: BTreeMap::new(),
        })
    }
    async fn authorized(&mut self, id: &str) -> Result<bool, Error> {
        if !valid_actor(id) {
            return Err(Error::Rejected);
        }
        if let Some(allowed) = self.cache.get(id) {
            return Ok(*allowed);
        }
        let allowed = super::permissions::can_contribute(
            &self.authority.api,
            &self.repo,
            (id, &self.actor),
            self.cred,
        )
        .await?;
        self.cache.insert(id.into(), allowed);
        Ok(allowed)
    }
}
async fn thread_feedback(
    thread: &Thread,
    attempts: &[&Attempt],
    permissions: &mut Permissions<'_>,
) -> Result<(SourceReviewConversation, Option<SourceReviewFeedbackItem>), Error> {
    let id = thread.id.to_string();
    number(&id)?;
    let ver = version(thread, None)?;
    let mut authorized = true;
    let mut parts = Vec::new();
    let mut messages = 0;
    for n in &thread.comments {
        let Some(text) = n.text().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if attempts.iter().any(|a| a.owns(thread.id, n)) {
            continue;
        }
        messages += 1;
        if permissions.authorized(&n.author.id).await? {
            parts.push(format!(
                "Author id={} comment={}:\n{}",
                n.author.id, n.id, text
            ));
        } else {
            authorized = false;
        }
    }
    let convo = SourceReviewConversation {
        id: id.clone(),
        version: ver,
        authorized: authorized && messages > 0,
    };
    let item = (!parts.is_empty()).then(|| {
        let body = parts.join("\n\n");
        SourceReviewFeedbackItem {
            key: format!("conversation:{id}"),
            version: hash(&body),
            author: "discussion participants".into(),
            location: thread
                .thread_context
                .as_ref()
                .and_then(|c| c["filePath"].as_str())
                .map(str::to_owned)
                .or(Some(id)),
            body,
        }
    });
    Ok((convo, item))
}
async fn single(
    a: &AzureDevOpsAuthority,
    review: &SourceReviewReceipt,
    thread: &str,
    cred: SourceDeliveryCredential<'_>,
) -> Result<Thread, Error> {
    a.thread((&review.repository, &review.review_id, thread), cred)
        .await
}
async fn set_status(
    a: &AzureDevOpsAuthority,
    input: (&SourceReviewReceipt, &str, &str),
    cred: SourceDeliveryCredential<'_>,
) -> Result<(), Error> {
    let (pr, id, status) = input;
    let mut path = threads_path(&pr.repository, &pr.review_id)?;
    path.push(id);
    let out: Thread = a
        .api
        .json(
            ApiRequest::write(&path, Method::PATCH, json!({"status":status})),
            cred,
        )
        .await?;
    if out.id.to_string() != id || out.status.as_deref() != Some(status) {
        return Err(Error::identity("Azure did not confirm thread status"));
    }
    Ok(())
}
async fn changed(
    a: &AzureDevOpsAuthority,
    input: (&SourceReviewReceipt, &Thread),
    cred: SourceDeliveryCredential<'_>,
) -> Result<SourceReviewResolution, Error> {
    let (pr, thread) = input;
    if !thread.is_deleted && !open(thread)? {
        let id = thread.id.to_string();
        set_status(a, (pr, &id, "active"), cred).await?;
        if !open(&single(a, pr, &id, cred).await?)? {
            return Err(Error::Unavailable);
        }
    }
    Ok(SourceReviewResolution::Changed)
}
impl Attempt {
    fn recover_reply(&mut self, t: &Thread) -> Result<(), Error> {
        if self.reply.is_none() {
            self.reply = Some(unique_reply(t.comments.iter().filter_map(|n| {
                (n.author.id == self.author && n.text().is_some_and(|b| hash(b) == self.body_hash))
                    .then_some(n.id)
            }))?);
        }
        Ok(())
    }
    fn unchanged(&self, t: &Thread) -> Result<bool, Error> {
        Ok(!t.is_deleted
            && version(t, self.reply)? == self.version
            && t.comments.iter().any(|n| self.owns(t.id, n)))
    }
}
impl Permissions<'_> {
    async fn all(&mut self, t: &Thread) -> Result<bool, Error> {
        for n in t
            .comments
            .iter()
            .filter(|n| n.text().is_some_and(|s| !s.trim().is_empty()))
        {
            if !self.authorized(&n.author.id).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
async fn settle(
    a: &AzureDevOpsAuthority,
    pr: &SourceReviewReceipt,
    attempt: &mut Attempt,
    permissions: &mut Permissions<'_>,
) -> Result<SourceReviewResolution, Error> {
    let cred = permissions.cred;
    let current = single(a, pr, &attempt.thread, cred).await?;
    attempt.recover_reply(&current)?;
    if !attempt.unchanged(&current)? {
        return changed(a, (pr, &current), cred).await;
    }
    if !permissions.all(&current).await? {
        return changed(a, (pr, &current), cred).await;
    }
    if !open(&current)? {
        return Ok(SourceReviewResolution::Resolved);
    }
    close(a, pr, attempt, cred).await
}
async fn close(
    a: &AzureDevOpsAuthority,
    pr: &SourceReviewReceipt,
    attempt: &Attempt,
    cred: SourceDeliveryCredential<'_>,
) -> Result<SourceReviewResolution, Error> {
    a.pull(pr, cred).await?;
    set_status(a, (pr, &attempt.thread, "fixed"), cred).await?;
    let after = single(a, pr, &attempt.thread, cred).await?;
    if !attempt.unchanged(&after)? {
        return changed(a, (pr, &after), cred).await;
    }
    Ok(if open(&after)? {
        SourceReviewResolution::Changed
    } else {
        SourceReviewResolution::Resolved
    })
}
async fn save(
    state: &mut Vec<Attempt>,
    next: Vec<Attempt>,
    writer: &dyn SourceReviewCheckpoint,
) -> Result<(), Error> {
    writer.retain(checkpoint(&next)?).await?;
    *state = next;
    Ok(())
}
async fn reconcile(
    a: &AzureDevOpsAuthority,
    input: (&SourceReviewReceipt, usize, &mut Vec<Attempt>),
    perms: &mut Permissions<'_>,
    writer: &dyn SourceReviewCheckpoint,
) -> Result<SourceReviewResolution, Error> {
    let (pr, index, state) = input;
    let mut next = state.clone();
    let result = settle(a, pr, &mut next[index], perms).await?;
    next[index].retired = result == SourceReviewResolution::Changed;
    if next[index].reply != state[index].reply || next[index].retired != state[index].retired {
        save(state, next, writer).await?;
    }
    Ok(result)
}
impl Permissions<'_> {
    async fn reconcile(
        &mut self,
        pr: &SourceReviewReceipt,
        state: &mut Vec<Attempt>,
        writer: &dyn SourceReviewCheckpoint,
    ) -> Result<bool, Error> {
        let mut changed = false;
        for index in 0..state.len() {
            if state[index].matches(pr) && !state[index].retired {
                changed |= reconcile(self.authority, (pr, index, state), self, writer).await?
                    == SourceReviewResolution::Changed;
            }
        }
        Ok(changed)
    }
}
pub(super) async fn reconcile_merge(
    a: &AzureDevOpsAuthority,
    pr: &SourceReviewReceipt,
    cred: SourceDeliveryCredential<'_>,
    writer: &dyn SourceReviewCheckpoint,
) -> Result<bool, Error> {
    let mut state = a.resolutions.0.lock().await;
    if state.iter().any(|s| s.matches(pr) && !s.retired) {
        Permissions::new(a, pr, cred)
            .await?
            .reconcile(pr, &mut state, writer)
            .await
    } else {
        Ok(false)
    }
}
pub(super) async fn inspect(
    a: &AzureDevOpsAuthority,
    pr: &SourceReviewReceipt,
    cred: SourceDeliveryCredential<'_>,
    writer: &dyn SourceReviewCheckpoint,
) -> Result<SourceReviewFeedback, Error> {
    let mut permissions = Permissions::new(a, pr, cred).await?;
    let mut state = a.resolutions.0.lock().await;
    permissions.reconcile(pr, &mut state, writer).await?;
    let prior: Vec<_> = state.iter().filter(|p| p.matches(pr)).collect();
    let mut result = SourceReviewFeedback {
        items: vec![],
        conversations: vec![],
    };
    for thread in a.threads(&pr.repository, &pr.review_id, cred).await? {
        if !open(&thread)? {
            continue;
        }
        let (conversation, item) = thread_feedback(&thread, &prior, &mut permissions).await?;
        result.conversations.push(conversation);
        result.items.extend(item);
    }
    a.pull(pr, cred).await?;
    Ok(result)
}
pub(super) async fn resolve(
    a: &AzureDevOpsAuthority,
    req: SourceReviewResolutionRequest<'_>,
    cred: SourceDeliveryCredential<'_>,
) -> Result<SourceReviewResolution, Error> {
    let SourceReviewResolutionRequest {
        review: pr,
        response,
        checkpoint: writer,
    } = req;
    let mut permissions = Permissions::new(a, pr, cred).await?;
    let mut state = a.resolutions.0.lock().await;
    if let Some(outcome) = permissions.existing(&req, &mut state).await? {
        return Ok(outcome);
    }
    if !permissions.can_respond(&req, &state).await? {
        return Ok(SourceReviewResolution::Changed);
    }
    let body = reply_body(response);
    reserve(&mut state, &req, &body, &permissions.actor).await?;
    let id = permissions.post(&req, &body, &mut state).await?;
    let i = state.len() - 1;
    let mut next = state.clone();
    next[i].reply = Some(id);
    save(&mut state, next, writer).await?;
    permissions.cache.clear();
    reconcile(a, (pr, i, &mut state), &mut permissions, writer).await
}
impl Permissions<'_> {
    async fn existing(
        &mut self,
        req: &SourceReviewResolutionRequest<'_>,
        state: &mut Vec<Attempt>,
    ) -> Result<Option<SourceReviewResolution>, Error> {
        let SourceReviewResolutionRequest {
            review: pr,
            response,
            checkpoint: writer,
        } = *req;
        let response_hash = response_hash(response)?;
        for index in 0..state.len() {
            if !state[index].matches(pr) || state[index].thread != response.thread_id {
                continue;
            }
            let same = state[index].response_hash == response_hash;
            if state[index].retired {
                if same {
                    return Ok(Some(SourceReviewResolution::Changed));
                }
            } else {
                let resolved = reconcile(self.authority, (pr, index, state), self, writer).await?;
                if same || resolved == SourceReviewResolution::Changed {
                    return Ok(Some(resolved));
                }
            }
        }
        Ok(None)
    }
    async fn can_respond(
        &mut self,
        req: &SourceReviewResolutionRequest<'_>,
        state: &[Attempt],
    ) -> Result<bool, Error> {
        let pr = req.review;
        let response = req.response;
        let current = single(self.authority, pr, &response.thread_id, self.cred).await?;
        if !open(&current)? || version(&current, None)? != response.version {
            return Ok(false);
        }
        let prior = state.iter().filter(|s| s.matches(pr)).collect::<Vec<_>>();
        Ok(thread_feedback(&current, &prior, self).await?.0.authorized)
    }
    async fn post(
        &self,
        req: &SourceReviewResolutionRequest<'_>,
        body: &str,
        state: &mut Vec<Attempt>,
    ) -> Result<u64, Error> {
        let SourceReviewResolutionRequest {
            review: pr,
            response,
            checkpoint: writer,
        } = *req;
        let mut path = threads_path(&pr.repository, &pr.review_id)?;
        path.extend([response.thread_id.as_str(), "comments"]);
        let reply: Note = match self
            .authority
            .api
            .json(
                ApiRequest::write(
                    &path,
                    Method::POST,
                    json!({"content":body,"parentCommentId":1,"commentType":"text"}),
                ),
                self.cred,
            )
            .await
        {
            Ok(note) => note,
            Err(error) => {
                if error.api_status() == Some(401) {
                    let mut next = state.clone();
                    next.pop();
                    save(state, next, writer).await?;
                }
                return Err(error);
            }
        };
        if reply.id == 0 || reply.text() != Some(body) || reply.author.id != self.actor {
            return Err(Error::identity("Azure returned an unexpected thread reply"));
        }
        Ok(reply.id)
    }
}
async fn reserve(
    state: &mut Vec<Attempt>,
    req: &SourceReviewResolutionRequest<'_>,
    body: &str,
    author: &str,
) -> Result<(), Error> {
    let SourceReviewResolutionRequest {
        review: pr,
        response,
        checkpoint: writer,
    } = *req;

    let mut next = state.clone();
    next.push(Attempt {
        repository: pr.repository.clone(),
        pr: pr.review_id.clone(),
        source: pr.head_branch.clone(),
        target: pr.target_branch.clone(),
        thread: response.thread_id.clone(),
        version: response.version.clone(),
        response_hash: response_hash(response)?,
        author: author.to_owned(),
        body_hash: hash(body),
        reply: Some(u64::MAX),
        retired: false,
    });
    checkpoint(&next)?;
    next.last_mut().unwrap().reply = None;
    save(state, next, writer).await
}
