use super::*;
use super::core::azure_devops::{
    api::{Api, ApiRequest},
    urls,
};
use crate::source_code_provider::SourceDeliveryCredential;

pub(super) async fn read(
    api: &IssueApi,
    forge: &SourceForgeIdentity,
    resource: (&SourceCommentDestination, bool),
    token: &str,
) -> Result<ResourceSnapshot, String> {
    let (d, checkout) = resource;
    let (value, canonical) = pull_request(api, d, token).await?;
    let body_field = if api.github() || api.forgejo() {
        "body"
    } else {
        "description"
    };
    let body = if api.boards.is_some() {
        value[body_field].as_str().unwrap_or_default().to_owned()
    } else {
        text(&value, body_field)?
    };
    let mut context = json!({"title": field(&value, "title")?, "body": body});
    let source = if checkout {
        let (scope, clone) = if let Some(azure) = &api.boards {
            azure_scope(azure, &value, &canonical, token).await?
        } else if api.gitlab() {
            gitlab_scope(api, &value, &canonical, token).await?
        } else {
            github_forgejo_scope(&value, &canonical)?
        };
        core::validate_comment_review_scope(&canonical, &scope).map_err(|e| e.to_string())?;
        let canonical_forge = SourceForgeIdentity {
            repository: SourceRepositoryId::new(&canonical.repository)
                .map_err(|e| e.to_string())?,
            ..forge.clone()
        };
        let source = source(
            &canonical_forge,
            &clone,
            field(&scope, "baseBranch")?,
            field(&scope, "headRevision")?,
        )?;
        context["reviewScope"] = scope;
        Some(source)
    } else {
        None
    };
    Ok(ResourceSnapshot {
        url: canonical.url,
        kind: ResourceKind::PullRequest,
        task: None,
        source,
        warnings: vec![],
        context,
    })
}

async fn pull_request(
    api: &IssueApi,
    d: &SourceCommentDestination,
    token: &str,
) -> Result<(Value, SourceCommentDestination), String> {
    let base = SourceForgeBaseUrl::new(d.base_url.as_deref().ok_or("missing forge base")?)
        .map_err(|e| e.to_string())?;
    let (value, url) = if let Some(azure) = &api.boards {
        let (project, repo) = d
            .repository
            .split_once('/')
            .ok_or("invalid Azure repository")?;
        let value: Value = azure
            .json(
                ApiRequest::get(&[
                    project,
                    "_apis",
                    "git",
                    "repositories",
                    repo,
                    "pullRequests",
                    &d.discussion_id,
                ]),
                SourceDeliveryCredential::token(token),
            )
            .await
            .map_err(|e| e.to_string())?;
        require(matches_id(&value, "pullRequestId", d))?;
        let target = &value["repository"];
        let matches = |name: &str, info: &Value| {
            ["name", "id"].iter().any(|key| {
                info[key]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            })
        };
        require(matches(project, &target["project"]) && matches(repo, target))?;
        let target = field(target, "webUrl")?;
        let url = format!("{target}/pullrequest/{}", d.discussion_id);
        let (_, path) = urls::repo_reference(target).ok_or("invalid Azure target repository")?;
        let expected = format!(
            "{}/{}",
            field(&value["repository"]["project"], "name")?,
            field(&value["repository"], "name")?
        );
        require(path.eq_ignore_ascii_case(&expected))?;
        (value, url)
    } else {
        let path = if api.gitlab() {
            segments(&[
                "projects",
                &d.repository,
                "merge_requests",
                &d.discussion_id,
            ])
        } else {
            let mut path = repo_path(d);
            path.extend(segments(&["pulls", &d.discussion_id]));
            path
        };
        let value = get(api, &path, token).await?;
        require(matches_id(
            &value,
            if api.gitlab() { "iid" } else { "number" },
            d,
        ))?;
        let url = field(&value, if api.gitlab() { "web_url" } else { "html_url" })?.to_owned();
        (value, url)
    };
    let canonical =
        core::discussion_at(&url, d.provider.id().as_str(), &base).map_err(|e| e.to_string())?;
    require(canonical.kind == d.kind && canonical.discussion_id == d.discussion_id)?;
    if api.boards.is_none() {
        require(if api.github() {
            canonical.repository.eq_ignore_ascii_case(&d.repository)
        } else {
            canonical.repository == d.repository
        })?;
    }
    Ok((value, canonical))
}
fn source(
    f: &SourceForgeIdentity,
    clone: &str,
    branch: &str,
    sha: &str,
) -> Result<ResolvedSource, String> {
    require(crate::source_code_provider::valid_git_revision(sha))?;
    Ok(ResolvedSource {
        repository: f.repository.clone(),
        branch: SourceBranchId::new(branch).map_err(|e| e.to_string())?,
        revision: SourceRevisionId::new(sha).map_err(|e| e.to_string())?,
        remote: Some(remote(f, clone)?),
        comparison: None,
    })
}
pub(super) fn repo_path(d: &SourceCommentDestination) -> Vec<String> {
    let mut p = vec!["repos".into()];
    p.extend(d.repository.split('/').map(String::from));
    p
}
fn matches_id(v: &Value, key: &str, d: &SourceCommentDestination) -> bool {
    v[key]
        .as_u64()
        .is_some_and(|id| id.to_string() == d.discussion_id)
}
fn github_forgejo_scope(
    value: &Value,
    d: &SourceCommentDestination,
) -> Result<(Value, String), String> {
    let repo = |side: &str| &value[side]["repo"]["full_name"];
    let scope = json!({
        "baseRepository":repo("base"), "baseBranch": value["base"]["ref"], "baseRevision": value["base"]["sha"],
        "headRepository":repo("head"), "headBranch": value["head"]["ref"], "headRevision": value["head"]["sha"],
    });
    let clone = field(&value["base"]["repo"], "clone_url")?.to_owned();
    let base = d.base_url.as_deref().ok_or("missing forge base")?;
    require(
        field(&value["head"]["repo"], "html_url")?
            == format!("{base}/{}", field(&scope, "headRepository")?),
    )?;
    Ok((scope, clone))
}
async fn gitlab_scope(
    api: &IssueApi,
    v: &Value,
    d: &SourceCommentDestination,
    token: &str,
) -> Result<(Value, String), String> {
    let project = get(api, &segments(&["projects", &d.repository]), token).await?;
    let head_id = v["source_project_id"]
        .as_u64()
        .ok_or("GitLab source project missing")?;
    require(
        project["id"].is_u64()
            && v["target_project_id"] == project["id"]
            && v["project_id"] == project["id"],
    )?;
    let fork = if project["id"] == head_id {
        None
    } else {
        Some(get(api, &segments(&["projects", &head_id.to_string()]), token).await?)
    };
    let head = fork.as_ref().unwrap_or(&project);
    require(head["id"] == head_id && v["diff_refs"]["head_sha"] == v["sha"])?;
    let base = d.base_url.as_deref().ok_or("missing forge base")?;
    require(field(head, "web_url")? == format!("{base}/{}", field(head, "path_with_namespace")?))?;
    let scope = json!({
        "baseRepository": project["path_with_namespace"], "headRepository": head["path_with_namespace"],
        "baseBranch":v["target_branch"], "baseRevision":v["diff_refs"]["start_sha"],
        "headBranch":v["source_branch"], "headRevision":v["sha"],
    });
    Ok((scope, field(&project, "http_url_to_repo")?.to_owned()))
}
async fn azure_scope(
    api: &Api,
    v: &Value,
    d: &SourceCommentDestination,
    token: &str,
) -> Result<(Value, String), String> {
    let cred = SourceDeliveryCredential::token(token);
    let target = &v["repository"];
    let (head, source_ref) = if v["forkSource"].is_null() {
        (d.repository.clone(), field(v, "sourceRefName")?)
    } else {
        let repo = &v["forkSource"]["repository"];
        let id = field(repo, "id")?;
        let project = field(&repo["project"], "id")?;
        let observed: Value = api
            .json(
                ApiRequest::get(&[project, "_apis", "git", "repositories", id]),
                cred,
            )
            .await
            .map_err(|e| e.to_string())?;
        let (org, path) =
            urls::repo_reference(field(&observed, "webUrl")?).ok_or("invalid Azure fork")?;
        require(
            &org == api.organization()
                && observed["id"] == id
                && observed["project"]["id"] == project,
        )?;
        let fork = &v["forkSource"];
        // Azure omits the fork ref's object ID on both Services and Server. The PR's
        // lastMergeSourceCommit identifies the head used for this comparison.
        require(
            fork["objectId"].is_null()
                || fork["objectId"] == v["lastMergeSourceCommit"]["commitId"],
        )?;
        (path, field(fork, "name")?)
    };
    let branch = |name: &str| -> Result<String, String> {
        name.strip_prefix("refs/heads/")
            .map(str::to_owned)
            .ok_or_else(|| "Azure PR has invalid branch".to_owned())
    };
    let scope = json!({
        "baseRepository":d.repository, "headRepository":head,
        "baseBranch":branch(field(v,"targetRefName")?)?, "baseRevision":v["lastMergeTargetCommit"]["commitId"],
        "headBranch":branch(source_ref)?, "headRevision":v["lastMergeSourceCommit"]["commitId"],
    });
    let url = field(target, "webUrl")?.to_owned();
    Ok((scope, url))
}

pub(super) async fn issue_source(
    api: &IssueApi,
    resource: (&SourceForgeIdentity, &SourceCommentDestination),
    request: &ResourceRequest,
    token: &str,
) -> Result<Option<ResolvedSource>, String> {
    let (forge, d) = resource;
    if api.boards.is_some() {
        if request.branch.is_some() || request.revision.is_some() {
            return Err("Azure work items do not identify a repository".into());
        }
        return Ok(None);
    }
    let p = if api.gitlab() {
        segments(&["projects", &d.repository])
    } else {
        repo_path(d)
    };
    let repo = get(api, &p, token).await?;
    let clone = field(
        &repo,
        if api.gitlab() {
            "http_url_to_repo"
        } else {
            "clone_url"
        },
    )?;
    let branch = match &request.branch {
        Some(b) => b.as_str(),
        None => field(&repo, "default_branch")?,
    };
    let mut commit = p;
    if api.gitlab() {
        commit.push("repository".into());
    } else if api.forgejo() {
        commit.push("git".into());
    }
    commit.extend(segments(&[
        "commits",
        request.revision.as_ref().map_or(branch, |r| r.as_str()),
    ]));
    let found = get(api, &commit, token).await?;
    let sha = field(&found, if api.gitlab() { "id" } else { "sha" })?;
    require(request.revision.as_ref().is_none_or(|r| r.as_str() == sha))?;
    source(forge, clone, branch, sha).map(Some)
}
