//! Issue references that are independent of the forge receiving the code.
//!
//! Parsing is pure: no network or credentials; forge URLs reuse the issue destination grammar.
//! A run carries one issue as its canonical URL; the forge adapters decide how a review links to it.
use url::Url;

pub(crate) mod installation;
pub mod read;
pub(crate) mod write;

const MAX_URL_BYTES: usize = 2_048;
const MAX_KEY_PREFIX_BYTES: usize = 255;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IssueTracker {
    GitHub,
    /// An instance-scoped code-forge issue; its URL alone does not select credentials.
    Forge,
    Jira,
    Linear,
}

impl IssueTracker {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::Forge => "code forge",
            Self::Jira => "Jira",
            Self::Linear => "Linear",
        }
    }
}

/// One issue named by its canonical URL.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IssueRef {
    pub tracker: IssueTracker,
    /// `https://github.com`, `https://acme.atlassian.net` or `https://linear.app/acme`.
    pub site: String,
    /// `acme/api#12`, `PAY-412` or `ENG-42`.
    pub key: String,
    /// The canonical URL: query and fragment dropped, tracker keys uppercased.
    pub url: String,
}

impl IssueRef {
    /// The repository and number of a GitHub issue.
    #[must_use]
    pub fn github_issue(&self) -> Option<(&str, u64)> {
        let (repository, number) = self.key.rsplit_once('#')?;
        (self.tracker == IssueTracker::GitHub)
            .then(|| number.parse().ok().map(|number| (repository, number)))
            .flatten()
    }
}

/// The value of a delivery node's `issueNumber` field.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IssueField {
    /// An issue in the repository that receives the change.
    Number(u64),
    /// An issue anywhere, named by its URL.
    Url(IssueRef),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum IssueUrlError {
    #[error("expected a code-forge, Jira Cloud or Linear issue URL")]
    Unsupported,
    #[error(
        "Jira custom domains are not supported; use the issue's https://<site>.atlassian.net/browse/<KEY-n> URL"
    )]
    JiraCustomDomain,
}

/// Parses `issueNumber`: empty, a positive decimal, or an issue URL.
pub fn parse_issue_field(value: &str) -> Result<Option<IssueField>, IssueUrlError> {
    if value.is_empty() {
        return Ok(None);
    }
    if let Some(number) = canonical_number(value) {
        return Ok(Some(IssueField::Number(number)));
    }
    parse_issue_url(value).map(|issue| Some(IssueField::Url(issue)))
}

/// Parses an issue URL into its canonical form. Forge instance authorization happens before reads.
pub fn parse_issue_url(value: &str) -> Result<IssueRef, IssueUrlError> {
    if value.len() > MAX_URL_BYTES || value.chars().any(char::is_control) {
        return Err(IssueUrlError::Unsupported);
    }
    let url = Url::parse(value).map_err(|_| IssueUrlError::Unsupported)?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(IssueUrlError::Unsupported);
    }
    let host = url.host_str().ok_or(IssueUrlError::Unsupported)?;
    let segments = url
        .path_segments()
        .map(|segments| segments.filter(|segment| !segment.is_empty()).collect())
        .unwrap_or_else(Vec::new);
    let parsed = match host {
        "github.com" if url.port().is_none() => github(&segments),
        "linear.app" if url.port().is_none() => linear(&segments),
        _ if jira_site(host) && url.port().is_none() => jira(host, &url, &segments),
        _ => {
            if jira(host, &url, &segments).is_some()
                && matches!(segments.first(), Some(&"browse" | &"jira"))
            {
                return Err(IssueUrlError::JiraCustomDomain);
            }
            return forge_issue(value, &url).ok_or(IssueUrlError::Unsupported);
        }
    };
    parsed.ok_or(IssueUrlError::Unsupported)
}

/// Reuse issue delivery's URL grammar. The inferred base is syntax only, never token authority.
fn forge_issue(value: &str, url: &Url) -> Option<IssueRef> {
    use openengine_cluster_protocol::SourceForgeBaseUrl;
    let path = url.path().trim_end_matches('/');
    if path.split('/').rev().nth(2) == Some("_workitems") {
        let value = value.split(['?', '#']).next()?.trim_end_matches('/');
        let d = crate::source_code_provider::adapters::core::azure_devops::urls::discussion(value)?;
        let site = d.base_url?;
        return (d.kind == crate::source_code_provider::SourceDiscussionKind::Issue).then(|| {
            IssueRef {
                tracker: IssueTracker::Forge,
                site,
                key: format!("{}#{}", d.repository, d.discussion_id),
                url: d.url,
            }
        });
    }
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    let gitlab = matches!(
        parts.as_slice(),
        [_, _, .., "-", "issues" | "work_items", _]
    );
    let prefix = if gitlab {
        "".to_owned()
    } else {
        let length = parts.len().checked_sub(4)?;
        parts[..length].join("/")
    };
    let origin = url.origin().ascii_serialization();
    // Keep the established public trackers' stricter grammars.
    if ["github.com", "linear.app"].contains(&url.host_str()?) || jira_site(url.host_str()?) {
        return None;
    }
    let base = if prefix.is_empty() {
        origin
    } else {
        format!("{origin}/{prefix}")
    };
    let provider = if gitlab {
        "source.gitlab"
    } else {
        "source.github"
    };
    let destination = crate::native_v2_issue_delivery::destination::classify_at(
        value,
        provider,
        &SourceForgeBaseUrl::new(&base).ok()?,
    )
    .ok()?;
    let number = destination.issue?;
    Some(IssueRef {
        tracker: IssueTracker::Forge,
        site: base,
        key: format!("{}#{number}", destination.repository),
        url: url[..url::Position::AfterPath]
            .trim_end_matches('/')
            .to_owned(),
    })
}

/// The review parser's repository grammar, so review and change graphs accept the same issues.
fn github(segments: &[&str]) -> Option<IssueRef> {
    let [owner, repository, "issues", number] = segments else {
        return None;
    };
    let target = crate::native_v2_review::parse_review_url(&format!(
        "https://github.com/{owner}/{repository}/issues/{number}"
    ))
    .ok()?;
    Some(IssueRef {
        tracker: IssueTracker::GitHub,
        site: "https://github.com".to_owned(),
        key: format!("{}#{}", target.repository, target.number),
        url: target.url,
    })
}

fn linear(segments: &[&str]) -> Option<IssueRef> {
    let (workspace, key) = match segments {
        [workspace, "issue", key] | [workspace, "issue", key, _] => (workspace, tracker_key(key)?),
        _ => return None,
    };
    let workspace = workspace.to_ascii_lowercase();
    let valid = (1..=64).contains(&workspace.len())
        && workspace
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    valid.then(|| IssueRef {
        tracker: IssueTracker::Linear,
        site: format!("https://linear.app/{workspace}"),
        url: format!("https://linear.app/{workspace}/issue/{key}"),
        key,
    })
}

fn jira_site(host: &str) -> bool {
    host.strip_suffix(".atlassian.net").is_some_and(|site| {
        !site.is_empty()
            && site.len() <= 63
            && site
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

fn jira(host: &str, url: &Url, segments: &[&str]) -> Option<IssueRef> {
    // Boards and project views name the open issue in `selectedIssue`; other paths do not.
    let selected = url
        .query_pairs()
        .find(|(name, _)| name == "selectedIssue")
        .map(|(_, value)| value.into_owned())
        .filter(|_| segments.first() == Some(&"jira"));
    let key = match (selected, segments) {
        (_, ["browse", key]) => tracker_key(key)?,
        (Some(key), _) => tracker_key(&key)?,
        (None, [.., key]) if segments.contains(&"projects") => tracker_key(key)?,
        _ => return None,
    };
    Some(IssueRef {
        tracker: IssueTracker::Jira,
        site: format!("https://{host}"),
        url: format!("https://{host}/browse/{key}"),
        key,
    })
}

/// A Jira or Linear issue key, `PROJECT-n`, uppercased.
fn tracker_key(value: &str) -> Option<String> {
    let (project, number) = value.rsplit_once('-')?;
    canonical_number(number)?;
    let mut bytes = project.bytes();
    let valid = project.len() <= MAX_KEY_PREFIX_BYTES
        && bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    valid.then(|| value.to_ascii_uppercase())
}

fn canonical_number(value: &str) -> Option<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|number| *number > 0 && number.to_string() == value)
}

#[cfg(test)]
#[path = "issue_tracker/tests.rs"]
mod tests;
