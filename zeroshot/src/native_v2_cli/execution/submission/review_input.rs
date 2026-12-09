//! Resolve a resource independently of its graph, checkout and publication destination.
use std::ffi::OsString;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::native_v2_cli::{
    snapshot::SnapshotCache,
    support::{invalid, io},
};
#[cfg(test)]
use crate::native_v2_cli::snapshot::cache_key;
type ReviewCache = SnapshotCache<SnapshotIdentity>;
use crate::native_v2_cli::{NativeV2CliBackend, NativeV2CliError, RunCommand, RunInput};
use crate::native_v2_review::{PreparedReview, ReviewResolutionAccess, ReviewResolutionRequest};
use crate::native_v2_cli::local::native_forge::ResourceReader;

pub(super) async fn resolve<B: NativeV2CliBackend>(
    run: &RunCommand,
    profile: &super::ResolvedRunProfile,
    backend: &B,
    available: &dyn Fn(&str) -> Option<OsString>,
) -> Result<super::SubmissionInput, NativeV2CliError> {
    use crate::native_v2_review::resource::{ResourceRequest, requests_context};
    let mut input = super::SubmissionInput::capture(run)?;
    let RunInput::TaskFrom {
        url,
        input: additional,
        connection,
    } = &run.input
    else {
        return Ok(input);
    };
    let schema = &profile.graph.initial_input;
    crate::native_v2_review::resource::validate_input_schema(schema).map_err(|e| invalid(&e))?;
    let mut extra = additional_input(additional.as_deref())?;
    let use_checkout = run.workspace.is_none()
        && requests_context(schema, "reviewScope")
        && run.repository.is_none();
    let request = ResourceRequest {
        submission_key: run.submission_key.clone(),
        url: url.clone(),
        input: schema.clone(),
        connection: connection.clone(),
        branch: run.branch.clone().filter(|_| use_checkout),
        revision: run.revision.clone().filter(|_| use_checkout),
    };
    let authored = (&input.environment, &extra);
    // A resolver holding a named credential owns its retry snapshot too. A revoked or
    // replaced connection must be checked before an earlier result can be disclosed.
    let named = backend
        .resolve_resource(run.target.as_deref(), request.clone(), &profile.runtime)
        .await?;
    let mut prepared = match named {
        Some(mut prepared) => {
            if use_checkout
                && run.target.is_none()
                && let Some(source) = &mut prepared.source
            {
                let cache =
                    cache_for(run, profile, Some("local-checkout".into()), authored).await?;
                bind_named_checkout(run, &prepared.initial_input, source, cache.as_ref()).await?;
            }
            prepared
        }
        None if connection.is_some() => {
            return Err(invalid(
                "target does not support the requested resource connection",
            ));
        }
        None => {
            resolve_native(
                run,
                profile,
                backend,
                NativeRead {
                    request: &request,
                    authored,
                    available,
                    use_checkout,
                },
            )
            .await?
        }
    };
    if !use_checkout {
        prepared.source = None;
    }
    if let (Some(source), Some(key)) = (prepared.source.as_mut(), run.source_connection.as_ref()) {
        bind_transport(source, key)?;
    }
    for warning in &prepared.warnings {
        eprintln!("warning: {warning}");
    }
    if let Some(links) = extra.remove("linkedIssueUrls") {
        linked::append(run, profile, backend, (&mut prepared, links)).await?;
    }
    let projected = prepared
        .initial_input
        .as_object_mut()
        .ok_or_else(|| invalid("resource resolver returned invalid input"))?;
    projected.extend(extra);
    schema
        .validate_value(&prepared.initial_input)
        .map_err(|e| invalid(&e.to_string()))?;
    input.review_source = prepared.source;
    input.initial_input = Some(prepared.initial_input);
    Ok(input)
}

fn additional_input(
    path: Option<&std::path::Path>,
) -> Result<serde_json::Map<String, serde_json::Value>, NativeV2CliError> {
    let extra = path
        .map(|path| {
            super::read_json::<serde_json::Map<String, serde_json::Value>>("additional input", path)
        })
        .transpose()?
        .unwrap_or_default();
    if let Some(name) = extra
        .keys()
        .find(|k| matches!(k.as_str(), "url" | "task" | "context" | "issueNumber"))
    {
        return Err(invalid(&format!(
            "--input collides with resolved field {name}"
        )));
    }
    Ok(extra)
}

fn bind_transport(
    source: &mut openengine_cluster_protocol::ResolvedSource,
    key: &openengine_cluster_protocol::ConnectionKey,
) -> Result<(), NativeV2CliError> {
    let remote = match &mut source.remote {
        Some(remote) => remote,
        None => {
            let url = openengine_cluster_protocol::GitRemoteUrl::new(
                crate::source_code_provider::adapters::core::source_remote(source),
            )
            .map_err(|e| invalid(&e.to_string()))?;
            let forge = crate::source_code_provider::adapters::core::source_forge(source);
            source
                .remote
                .insert(openengine_cluster_protocol::ResolvedGitRemote {
                    url,
                    forge,
                    connection: None,
                })
        }
    };
    remote.connection = Some(key.clone());
    Ok(())
}

#[path = "review_input/linked.rs"]
mod linked;

type AuthoredInput<'a> = (
    &'a Option<openengine_cluster_protocol::RuntimeEnvironment>,
    &'a serde_json::Map<String, serde_json::Value>,
);

struct NativeRead<'a> {
    request: &'a openengine_cluster_protocol::ResourceRequest,
    authored: AuthoredInput<'a>,
    available: &'a dyn Fn(&str) -> Option<OsString>,
    use_checkout: bool,
}

async fn resolve_native<B: NativeV2CliBackend>(
    run: &RunCommand,
    profile: &super::ResolvedRunProfile,
    backend: &B,
    read: NativeRead<'_>,
) -> Result<openengine_cluster_protocol::PreparedResource, NativeV2CliError> {
    use crate::native_v2_review::resource::resource_url;
    let request = read.request;
    let (_, kind) = resource_url(&request.url).map_err(|e| invalid(&e))?;
    let public_github = crate::native_v2_review::parse_review_url(&request.url).is_ok();
    let token = super::GitHubTokenScope::new(run.target.is_some(), run.forward_github_token)
        .forwarded_token(read.available)?;
    let access = ReviewResolutionAccess {
        runtime: &profile.runtime,
        github_token: token.as_deref(),
    };
    let issue = native_issue(&request.url)?;
    let reader = if !public_github
        && issue
            .as_ref()
            .is_none_or(|r| r.tracker == crate::issue_tracker::IssueTracker::Forge)
    {
        Some(ResourceReader::new(&request.url, run.source_forge.as_ref(), read.available).await?)
    } else {
        None
    };
    let namespace = if run.submission_key.is_none() {
        None
    } else if public_github {
        backend
            .review_cache_namespace(run.target.as_deref(), token.as_deref())
            .await?
    } else {
        tracker_namespace(
            backend,
            run.target.as_deref(),
            read.available,
            reader.as_ref(),
        )
        .await?
    };
    let cache = cache_for(run, profile, namespace, read.authored).await?;
    if let Some(cached) = cache
        .as_ref()
        .map(|c| c.read::<serde_json::Value>())
        .transpose()?
        .flatten()
    {
        return restore_native(cached, request, kind);
    }
    let snapshot = if public_github {
        let legacy = ReviewResolutionRequest {
            url: request.url.clone(),
            branch: request.branch.clone(),
            revision: request.revision.clone(),
        };
        let resolved = backend
            .resolve_review(run.target.as_deref(), legacy, access)
            .await?;
        review_snapshot(resolved, kind)?
    } else if let Some(reader) = reader {
        reader.read(request).await?
    } else if let Some(issue) = issue {
        crate::issue_tracker::read::read_task(&issue, read.available)
            .await
            .map_err(|e| invalid(&e.to_string()))?
            .into()
    } else {
        return Err(invalid("unknown resource provider"));
    };
    let mut prepared = snapshot.project(&request.input).map_err(|e| invalid(&e))?;
    if !read.use_checkout {
        prepared.source = None;
    } else if let Some(source) = &mut prepared.source {
        if run.target.is_none() {
            inspect_local_review(
                run.cwd.as_deref().unwrap_or(std::path::Path::new(".")),
                &prepared.initial_input,
                source,
                run.revision.is_some(),
            )
            .await?;
        } else if public_github {
            // Targets exposing only the original GitHub route accept its original source shape.
            source.comparison = None;
        }
    }
    if let Some(cache) = cache {
        cache.write(&prepared)?;
    }
    Ok(prepared)
}

fn native_issue(url: &str) -> Result<Option<crate::issue_tracker::IssueRef>, NativeV2CliError> {
    use crate::issue_tracker::{parse_issue_url, IssueUrlError};
    match parse_issue_url(url) {
        Ok(issue) => Ok(Some(issue)),
        Err(IssueUrlError::JiraCustomDomain) => Err(invalid(
            "Jira custom domains require a read connection with RESOURCE_WEB_URL and the canonical RESOURCE_BASE_URL",
        )),
        Err(_) => Ok(None),
    }
}

/// Older versions stored a PreparedReview or a projected issue task under the same key.
fn restore_native(
    cached: serde_json::Value,
    request: &openengine_cluster_protocol::ResourceRequest,
    kind: openengine_cluster_protocol::ResourceKind,
) -> Result<openengine_cluster_protocol::PreparedResource, NativeV2CliError> {
    let prepared = if cached.get("kind").is_some() {
        serde_json::from_value(cached).map_err(|_| invalid("invalid cached resource"))?
    } else if cached.get("source").is_some() {
        let old: PreparedReview =
            serde_json::from_value(cached).map_err(|_| invalid("invalid cached review"))?;
        review_snapshot(old, kind)?
            .project(&request.input)
            .map_err(|e| invalid(&e))?
    } else {
        openengine_cluster_protocol::PreparedResource {
            url: request.url.clone(),
            kind,
            initial_input: cached,
            source: None,
            warnings: vec![],
        }
    };
    Ok(prepared)
}

fn review_snapshot(
    review: PreparedReview,
    kind: openengine_cluster_protocol::ResourceKind,
) -> Result<crate::native_v2_review::resource::ResourceSnapshot, NativeV2CliError> {
    let mut input = review.initial_input;
    let url = input["url"]
        .as_str()
        .ok_or_else(|| invalid("missing resolved URL"))?
        .to_owned();
    Ok(crate::native_v2_review::resource::ResourceSnapshot {
        url,
        kind,
        context: input["context"].take(),
        source: Some(review.source),
        task: None,
        warnings: vec![],
    })
}

/// Locally read issue snapshots stay with the target's identity and the credentials that
/// read them; those credentials take the place a direct target gives the GitHub token.
async fn tracker_namespace<B: NativeV2CliBackend>(
    backend: &B,
    target: Option<&str>,
    available: &dyn Fn(&str) -> Option<OsString>,
    forge_reader: Option<&ResourceReader>,
) -> Result<Option<String>, NativeV2CliError> {
    let mut reader = [
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        "JIRA_CLOUD_ID",
        "LINEAR_API_KEY",
    ]
    .map(|name| {
        available(name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    })
    .join("\n");
    if let Some(forge_reader) = forge_reader {
        reader.push_str(&forge_reader.cache_identity());
    }
    let Some(target) = target else {
        return Ok(Some(format!(
            "tracker:local:{:x}",
            Sha256::digest(reader.as_bytes())
        )));
    };
    let namespace = backend
        .review_cache_namespace(Some(target), Some(&reader))
        .await?;
    Ok(namespace.map(|ns| format!("tracker:{ns}:{:x}", Sha256::digest(reader.as_bytes()))))
}

#[cfg(test)]
async fn cached<T: serde::de::DeserializeOwned + Serialize>(
    cache: Option<&ReviewCache>,
    fetch: impl std::future::Future<Output = Result<Option<T>, NativeV2CliError>>,
) -> Result<Option<T>, NativeV2CliError> {
    if let Some(value) = cache.map(|c| c.read()).transpose()?.flatten() {
        return Ok(Some(value));
    }
    let value = fetch.await?;
    if let (Some(cache), Some(prepared)) = (cache, &value) {
        cache.write(prepared)?;
    }
    Ok(value)
}

fn review_request(run: &RunCommand) -> Option<ReviewResolutionRequest> {
    let RunInput::TaskFrom { url, .. } = &run.input else {
        return None;
    };
    Some(ReviewResolutionRequest {
        url: url.clone(),
        branch: run.branch.clone(),
        revision: run.revision.clone(),
    })
}

async fn cache_for(
    run: &RunCommand,
    profile: &super::ResolvedRunProfile,
    namespace: Option<String>,
    authored: AuthoredInput<'_>,
) -> Result<Option<ReviewCache>, NativeV2CliError> {
    let (Some(key), Some(namespace)) = (&run.submission_key, namespace) else {
        return Ok(None);
    };
    let mut identity = snapshot_identity(run, profile, authored.0.as_ref())?;
    if !authored.1.is_empty()
        || run.workspace.is_some()
        || run.repository.is_some()
        || run.source_forge.is_some()
        || run.source_connection.is_some()
    {
        identity.additional_digest = Some(format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(
                    authored.1,
                    &run.workspace,
                    run.repository.as_ref().map(|r| r.as_str()),
                    run.source_forge
                        .as_ref()
                        .map(|f| (&f.provider, &f.base_url)),
                    &run.source_connection
                ))
                .map_err(|_| invalid("invalid additional input"))?
            )
        ));
    }
    if let Some(workspace) = &identity.workspace {
        crate::native_v2_local::validate_workspace_state(
            workspace,
            &crate::native_v2_cli::default_local_state_root()?,
        )
        .map_err(|error| invalid(&error.to_string()))?;
    }
    ReviewCache::open(
        crate::native_v2_cli::default_local_state_root()?.join("review-inputs"),
        &namespace,
        key,
        identity,
    )
    .await
    .map(Some)
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SnapshotIdentity {
    request: ReviewResolutionRequest,
    workspace: Option<PathBuf>,
    authored_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    additional_digest: Option<String>,
}

fn snapshot_identity(
    run: &RunCommand,
    profile: &super::ResolvedRunProfile,
    environment: Option<&openengine_cluster_protocol::RuntimeEnvironment>,
) -> Result<SnapshotIdentity, NativeV2CliError> {
    let workspace = (run.target.is_none() && run.workspace.is_none())
        .then(|| {
            crate::native_v2_local::local_resolved_source(
                run.cwd.as_deref().unwrap_or(std::path::Path::new(".")),
                std::path::Path::new("git"),
            )
            .map(|(workspace, _)| workspace)
            .map_err(|error| invalid(&error.to_string()))
        })
        .transpose()?;
    let authored = serde_json::to_vec(&(
        &run.title,
        &profile.graph,
        &profile.runtime,
        &profile.remote_selector,
        environment,
    ))
    .map_err(|_| invalid("review retry identity is invalid"))?;
    Ok(SnapshotIdentity {
        request: review_request(run).ok_or_else(|| invalid("review input is unavailable"))?,
        workspace,
        additional_digest: None,
        authored_digest: format!("{:x}", Sha256::digest(authored)),
    })
}

#[cfg(test)]
#[path = "review_input/tests.rs"]
mod tests;

#[cfg(test)]
async fn local_snapshot(
    run: &RunCommand,
    prepared: &mut PreparedReview,
    frozen: bool,
) -> Result<(), NativeV2CliError> {
    if run.target.is_some() {
        return Ok(());
    }
    let invoking = std::env::current_dir().map_err(io)?;
    let selected = run.cwd.as_deref().unwrap_or(&invoking);
    inspect_local_review(
        selected,
        &prepared.initial_input,
        &mut prepared.source,
        frozen,
    )
    .await
}

pub(super) async fn validate_local(
    params: &mut crate::native_v2_cli::PreparedRunRequest,
) -> Result<(), NativeV2CliError> {
    let invoking = std::env::current_dir().map_err(io)?;
    let selected = params.cwd.as_deref().unwrap_or(&invoking);
    let source = &mut params
        .source
        .as_mut()
        .ok_or_else(|| invalid("resolved local review source is unavailable"))?
        .resolved;
    inspect_local_review(selected, &params.intent.initial_input, source, true).await
}

// The target freezes native facts. A local issue review can use an unpushed HEAD,
// so the CLI freezes that independent choice under the checkout and authored run identity.
async fn bind_named_checkout(
    run: &RunCommand,
    input: &serde_json::Value,
    source: &mut openengine_cluster_protocol::ResolvedSource,
    cache: Option<&ReviewCache>,
) -> Result<(), NativeV2CliError> {
    let saved = cache
        .map(|c| c.read::<openengine_cluster_protocol::SourceRevisionId>())
        .transpose()?
        .flatten();
    let cwd = run.cwd.as_deref().unwrap_or(std::path::Path::new("."));
    inspect_local_review(cwd, input, source, run.revision.is_some()).await?;
    match saved {
        Some(revision) if revision != source.revision => Err(invalid(
            "local review checkout HEAD changed after the review snapshot was prepared",
        )),
        None => cache.map_or(Ok(()), |cache| cache.write(&source.revision)),
        _ => Ok(()),
    }
}

async fn inspect_local_review(
    selected: &std::path::Path,
    input: &serde_json::Value,
    source: &mut openengine_cluster_protocol::ResolvedSource,
    frozen: bool,
) -> Result<(), NativeV2CliError> {
    let (workspace, _) =
        crate::native_v2_local::local_resolved_source(selected, std::path::Path::new("git"))
            .map_err(|error| invalid(&error.to_string()))?;
    let head = clean_local_head(&workspace).await?;
    let remotes = local_git(&workspace, &["remote", "-v"]).await?;
    if source.remote.is_some() || source.comparison.is_some() || input.get("url").is_none() {
        use crate::source_code_provider::adapters::core;
        let forge = core::source_forge(source)
            .ok_or_else(|| invalid("cannot identify local review forge"))?;
        let base = core::forge_base_url(&forge).map_err(|e| invalid(&e.to_string()))?;
        if source.comparison.is_some() && source.revision.as_str() != head {
            return Err(invalid(
                "local PR review checkout HEAD does not match the resolved PR head",
            ));
        }
        let matches = remotes
            .lines()
            .filter_map(|l| l.split_whitespace().nth(1))
            .filter_map(|r| openengine_cluster_protocol::GitRemoteUrl::new(r).ok())
            .filter_map(|r| core::forge_identity_for(&r, forge.provider.as_str(), &base).ok())
            .any(|f| {
                let same = |repo| {
                    crate::native_v2_review::resource::same_repository(
                        &forge,
                        f.repository.as_str(),
                        repo,
                    )
                };
                same(source.repository.as_str())
                    || source
                        .comparison
                        .as_ref()
                        .is_some_and(|c| same(c.head_repository.as_str()))
            });
        if !matches {
            return Err(invalid(
                "local review checkout has no Git remote matching the issue or PR repository",
            ));
        }
    } else {
        require_review_head(input, &head)?;
        validate_local_repository(input, &remotes)?;
    }
    if frozen && source.revision.as_str() != head {
        return Err(invalid(
            "local review checkout HEAD changed after the review snapshot was prepared",
        ));
    }
    source.revision = openengine_cluster_protocol::SourceRevisionId::new(head)
        .map_err(|_| invalid("local review HEAD is invalid"))?;
    Ok(())
}

async fn clean_local_head(workspace: &std::path::Path) -> Result<String, NativeV2CliError> {
    let head = local_git(workspace, &["rev-parse", "--verify", "HEAD^{commit}"]).await?;
    let dirty = local_git(
        workspace,
        &["status", "--porcelain", "--untracked-files=no"],
    )
    .await?;
    if !dirty.is_empty() {
        return Err(invalid(
            "local review requires a checkout without tracked changes",
        ));
    }
    Ok(head)
}
fn require_review_head(input: &serde_json::Value, head: &str) -> Result<(), NativeV2CliError> {
    if input
        .pointer("/context/reviewScope/headRevision")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|expected| expected != head)
    {
        return Err(invalid(
            "local PR review checkout HEAD does not match the resolved PR head; select the matching worktree",
        ));
    }
    Ok(())
}

fn validate_local_repository(
    input: &serde_json::Value,
    remotes: &str,
) -> Result<(), NativeV2CliError> {
    let target =
        crate::native_v2_review::parse_review_url(input["url"].as_str().unwrap_or_default())
            .map_err(|error| invalid(&error.to_string()))?;

    let head_repository = input
        .pointer("/context/reviewScope/headRepository")
        .and_then(serde_json::Value::as_str);
    let matches = remotes
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .filter_map(crate::source_code_provider::adapters::core::github_repository_reference)
        .any(|repository| {
            repository.eq_ignore_ascii_case(&target.repository)
                || head_repository.is_some_and(|expected| repository.eq_ignore_ascii_case(expected))
        });
    if !matches {
        return Err(invalid(
            "local review checkout has no Git remote matching the issue or PR repository",
        ));
    }
    Ok(())
}

async fn local_git(workspace: &std::path::Path, args: &[&str]) -> Result<String, NativeV2CliError> {
    let mut command = tokio::process::Command::new("git");
    crate::native_v2_delivery::command::remove_repository_environment(command.as_std_mut());
    command
        .current_dir(workspace)
        .arg("-c")
        .arg("core.hooksPath=/dev/null")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null());
    let output = crate::native_v2_delivery::command::capture_sensitive(
        &mut command,
        std::time::Duration::from_secs(10),
        &[],
    )
    .await
    .map_err(|_| invalid("local review Git inspection failed"))?;
    if output.diagnostic().exit_status != Some(0) || output.stdout_truncated() {
        return Err(invalid(
            "local review requires an exact committed Git checkout",
        ));
    }
    Ok(output.stdout().trim_end_matches(['\r', '\n']).to_owned())
}
