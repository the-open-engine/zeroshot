//! Public account discovery. Only API selection is forge-specific; Git cloning accepts any host.
use super::{RemoteSpec, is_valid_slug, sanitize_repo_name};
use crate::error::{Result, WorldError};
use reqwest::{Client, header::HeaderMap};
use serde_json::Value;
use std::{fmt, path::Path, time::Duration};

const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY_BYTES: u64 = 2 * 1024 * 1024;
const PAGE_SIZE: usize = 100;
// Bound work even when an API reports an endless sequence of pages.
const MAX_PAGES: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Forge {
    GitHub,
    GitLab,
    Codeberg,
}

impl Forge {
    fn host(self) -> &'static str {
        match self {
            Self::GitHub => "github.com",
            Self::GitLab => "gitlab.com",
            Self::Codeberg => "codeberg.org",
        }
    }

    fn api_base(self) -> &'static str {
        match self {
            Self::GitHub => "https://api.github.com",
            Self::GitLab => "https://gitlab.com/api/v4",
            Self::Codeberg => "https://codeberg.org/api/v1",
        }
    }

    fn listing_path(self, name: &str, user: bool) -> String {
        match (self, user) {
            (Self::GitLab, false) => format!("/groups/{name}/projects"),
            (Self::GitLab, true) => format!("/users/{name}/projects"),
            (_, false) => format!("/orgs/{name}/repos"),
            (_, true) => format!("/users/{name}/repos"),
        }
    }

    fn listing_query(self, user: bool) -> Vec<(&'static str, &'static str)> {
        match self {
            Self::GitHub => vec![("type", "public"), ("sort", "pushed")],
            Self::GitLab => {
                let mut query = vec![
                    ("visibility", "public"),
                    ("archived", "false"),
                    ("order_by", "star_count"),
                    ("sort", "desc"),
                ];
                if !user {
                    query.extend([("include_subgroups", "true"), ("with_shared", "false")]);
                }
                query
            }
            Self::Codeberg => Vec::new(),
        }
    }

    fn repository(self, value: &Value) -> Option<(RemoteSpec, u64)> {
        let gitlab = self == Self::GitLab;
        if value["fork"].as_bool() == Some(true)
            || value["archived"].as_bool() == Some(true)
            || value["private"].as_bool() == Some(true)
            || (gitlab
                && (!value["forked_from_project"].is_null()
                    || value["visibility"].as_str().is_some_and(|v| v != "public")))
        {
            return None;
        }
        let (url_field, name_field, star_field) = match self {
            Self::GitHub => ("clone_url", "name", "stargazers_count"),
            Self::GitLab => ("http_url_to_repo", "path", "star_count"),
            Self::Codeberg => ("clone_url", "name", "stars_count"),
        };
        let url = value[url_field].as_str()?.to_owned();
        let repo_name = value[name_field]
            .as_str()
            .map(sanitize_repo_name)
            .unwrap_or_else(|| sanitize_repo_name(&url));
        Some((
            RemoteSpec {
                url,
                repo_name,
                branch: None,
            },
            value[star_field].as_u64().unwrap_or(0),
        ))
    }
}

/// A public organization, group, or user on a supported forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgSpec {
    pub name: String,
    forge: Forge,
}

impl fmt::Display for OrgSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.forge.host(), self.name)
    }
}

/// Parse `@org` (GitHub), or an account URL on github.com, gitlab.com, or codeberg.org.
/// Existing local paths take precedence. Repository URLs remain clone targets.
pub fn parse_org_spec(raw: &str, cwd: &Path) -> Option<OrgSpec> {
    let s = raw.trim().trim_end_matches('/');
    if s.is_empty() || cwd.join(s).exists() {
        return None;
    }
    if let Some(name) = s.strip_prefix('@') {
        return is_valid_slug(name).then(|| OrgSpec {
            name: name.to_owned(),
            forge: Forge::GitHub,
        });
    }
    let s = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let (host, name) = s.split_once('/')?;
    let forge = [Forge::GitHub, Forge::GitLab, Forge::Codeberg]
        .into_iter()
        .find(|forge| host == forge.host())?;
    is_valid_slug(name).then(|| OrgSpec {
        name: name.to_owned(),
        forge,
    })
}

fn client_builder(timeout: Duration) -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent("zeroshot-world")
        .connect_timeout(Duration::from_secs(5).min(timeout))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::limited(3))
}

fn http_error(error: reqwest::Error) -> WorldError {
    WorldError::External(if error.is_timeout() {
        "Discovery request timed out".into()
    } else {
        format!("Discovery request failed: {error}")
    })
}

async fn fetch_json(
    client: &Client,
    url: &str,
    query: &[(&str, String)],
) -> Result<(Value, HeaderMap)> {
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .query(query)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(http_error)?;
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BODY_BYTES)
    {
        return Err(WorldError::External(
            "Discovery response is too large".into(),
        ));
    }
    let headers = response.headers().clone();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(http_error)? {
        if (bytes.len() + chunk.len()) as u64 > MAX_BODY_BYTES {
            return Err(WorldError::External(
                "Discovery response is too large".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((serde_json::from_slice(&bytes)?, headers))
}

fn has_next_page(headers: &HeaderMap, count: usize) -> bool {
    if let Some(next) = headers.get("x-next-page") {
        return !next.as_bytes().is_empty();
    }
    if headers.contains_key(reqwest::header::LINK) {
        return headers.get_all(reqwest::header::LINK).iter().any(|value| {
            value.to_str().is_ok_and(|links| {
                links.split(',').any(|link| {
                    link.split(';')
                        .skip(1)
                        .any(|part| matches!(part.trim(), "rel=\"next\"" | "rel=next"))
                })
            })
        });
    }
    count == PAGE_SIZE
}

async fn list_repos(
    client: &Client,
    forge: Forge,
    url: &str,
    query: &[(&str, &str)],
    search: bool,
    limit: usize,
) -> Result<Vec<RemoteSpec>> {
    let mut repos = Vec::new();
    for page in 1..=MAX_PAGES {
        let mut query: Vec<_> = query.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
        let size_key = if forge == Forge::Codeberg {
            "limit"
        } else {
            "per_page"
        };
        query.extend([
            ("page", page.to_string()),
            (size_key, PAGE_SIZE.to_string()),
        ]);
        let (payload, headers) = match fetch_json(client, url, &query).await {
            Ok(page) => page,
            // A later failure must not discard repositories from successful pages.
            Err(_) if !repos.is_empty() => break,
            Err(error) => return Err(error),
        };
        let Some(items) = (if search { &payload["items"] } else { &payload }).as_array() else {
            if !repos.is_empty() {
                break;
            }
            return Err(WorldError::External(
                "Invalid discovery repository list".into(),
            ));
        };
        repos.extend(items.iter().filter_map(|value| forge.repository(value)));
        // GitHub search is already ordered by stars; lower-ranked pages cannot improve the set.
        let enough = search
            && repos
                .iter()
                .filter(|(repo, _)| repo.repo_name != ".github")
                .map(|(repo, _)| &repo.url)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                >= limit;
        if enough || !has_next_page(&headers, items.len()) {
            break;
        }
    }
    // Stable: equal star counts retain API order, including across pages.
    repos.sort_by_key(|(_, stars)| std::cmp::Reverse(*stars));
    if repos.iter().any(|(repo, _)| repo.repo_name != ".github") {
        repos.retain(|(repo, _)| repo.repo_name != ".github");
    }
    let mut seen = std::collections::BTreeSet::new();
    Ok(repos
        .into_iter()
        .map(|(repo, _)| repo)
        .filter(|repo| seen.insert(repo.url.clone()))
        .take(limit)
        .collect())
}

/// Fetch up to 24 most-starred public, non-fork, non-archived repositories (default 8).
/// Each source scans at most 10 pages of 100 repositories. GitHub search falls back to account
/// listings on errors, rate limits, or empty results; organization/group listings fall back to users.
/// Repositories from successful pages are retained if a later page fails.
pub fn fetch_org_repos(org: &OrgSpec, max_repos: usize) -> Result<Vec<RemoteSpec>> {
    let client = client_builder(HTTP_TIMEOUT).build().map_err(|e| {
        WorldError::External(format!("Could not create discovery HTTP client: {e}"))
    })?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(fetch_from_api(
            &client,
            org,
            org.forge.api_base(),
            max_repos,
        ))
}

async fn fetch_from_api(
    client: &Client,
    org: &OrgSpec,
    api_base: &str,
    max_repos: usize,
) -> Result<Vec<RemoteSpec>> {
    let limit = if max_repos == 0 {
        8
    } else {
        max_repos.clamp(1, 24)
    };
    let forge = org.forge;
    if forge == Forge::GitHub {
        let q = format!("user:{} fork:false archived:false", org.name);
        let query = [("q", q.as_str()), ("sort", "stars"), ("order", "desc")];
        if let Ok(repos) = list_repos(
            client,
            forge,
            &format!("{api_base}/search/repositories"),
            &query,
            true,
            limit,
        )
        .await
            && !repos.is_empty()
        {
            return Ok(repos);
        }
    }
    let mut last_error = None;
    let mut listed = false;
    for user in [false, true] {
        let url = format!("{api_base}{}", forge.listing_path(&org.name, user));
        match list_repos(
            client,
            forge,
            &url,
            &forge.listing_query(user),
            false,
            limit,
        )
        .await
        {
            Ok(repos) if !repos.is_empty() => return Ok(repos),
            Ok(_) => listed = true,
            Err(error) => last_error = Some(error),
        }
    }
    if !listed && let Some(error) = last_error {
        Err(WorldError::External(format!(
            "Could not list public repositories for '{org}': {error}"
        )))
    } else {
        Err(WorldError::NotFound(format!(
            "No public non-fork repositories found for '{org}'."
        )))
    }
}

#[cfg(test)]
mod tests;
