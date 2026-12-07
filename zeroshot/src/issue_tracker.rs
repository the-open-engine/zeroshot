//! Issue references that are independent of the forge receiving the code.
//!
//! Parsing is pure: no network, credentials, delivery or source-provider types. A run carries one
//! issue as its canonical URL; the forge adapters decide how a review links to it.
use url::Url;

pub mod read;

const MAX_URL_BYTES: usize = 2_048;
const MAX_KEY_PREFIX_BYTES: usize = 255;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IssueTracker {
    GitHub,
    Jira,
    Linear,
}

impl IssueTracker {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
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
    #[error("expected a GitHub, Jira Cloud or Linear issue URL")]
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

/// Parses a GitHub, Jira Cloud or Linear issue URL into its canonical form.
pub fn parse_issue_url(value: &str) -> Result<IssueRef, IssueUrlError> {
    if value.len() > MAX_URL_BYTES || value.chars().any(char::is_control) {
        return Err(IssueUrlError::Unsupported);
    }
    let url = Url::parse(value).map_err(|_| IssueUrlError::Unsupported)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(IssueUrlError::Unsupported);
    }
    let host = url.host_str().ok_or(IssueUrlError::Unsupported)?;
    let segments = url
        .path_segments()
        .map(|segments| segments.filter(|segment| !segment.is_empty()).collect())
        .unwrap_or_else(Vec::new);
    let parsed = match host {
        "github.com" => github(&segments),
        "linear.app" => linear(&segments),
        _ if jira_site(host) => jira(host, &url, &segments),
        _ => {
            return Err(match segments.as_slice() {
                ["browse", key] if tracker_key(key).is_some() => IssueUrlError::JiraCustomDomain,
                _ => IssueUrlError::Unsupported,
            });
        }
    };
    parsed.ok_or(IssueUrlError::Unsupported)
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
