//! Reads Jira Cloud and Linear issues as task text with the invoking shell's credentials.
use std::ffi::OsString;
use std::time::Duration;

use reqwest::header::HeaderMap;

use super::{IssueRef, IssueTracker};
use crate::source_code_provider::adapters::core::network::ForgeNetwork;
use crate::http_body::{BodyFailure, bounded_body};

pub(super) mod adf;
pub(super) mod jira;
pub(super) mod linear;
mod task;

pub use task::github_task;
pub(crate) use task::pull_request_task;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Comment pages read before the rest is reported as left out.
const MAX_COMMENT_PAGES: usize = 10;

/// The task text for one issue and its canonical URL as the tracker reports it now.
#[derive(Debug)]
pub struct IssueTask {
    /// Moved issues report their current key, so this can differ from the URL that was read.
    pub url: String,
    pub title: String,
    pub body: String,
    pub text: String,
    pub discussion: serde_json::Value,
    /// Shown to the person starting the run; the task text records the same facts.
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct IssueReadError(String);

impl IssueReadError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// Reads a Jira or Linear issue. GitHub issues are resolved by the review resolver.
pub async fn read_task(
    issue: &IssueRef,
    environment: &dyn Fn(&str) -> Option<OsString>,
) -> Result<IssueTask, IssueReadError> {
    let network = crate::source_code_provider::adapters::core::network::NETWORK_FIELDS
        .iter()
        .filter_map(|field| environment(field).map(|v| ((*field).to_owned(), v)))
        .map(|(key, value)| {
            value
                .into_string()
                .map(|v| (key, v))
                .map_err(|_| IssueReadError::new("tracker network settings require UTF-8"))
        })
        .collect::<Result<_, _>>()?;
    read_task_with_network(
        issue,
        &|name| environment(name),
        &ForgeNetwork::from_snapshot(&network),
    )
    .await
}

pub(crate) async fn read_task_with_network(
    issue: &IssueRef,
    environment: &(impl Fn(&str) -> Option<OsString> + ?Sized),
    network: &ForgeNetwork,
) -> Result<IssueTask, IssueReadError> {
    let http = network
        .client(http_builder())
        .map_err(|_| IssueReadError::new("tracker network configuration is unavailable"))?
        .build()
        .map_err(|_| IssueReadError::new("HTTP client is unavailable"))?;
    read_task_using(http, issue, &|name| environment(name)).await
}

async fn read_task_using(
    http: reqwest::Client,
    issue: &IssueRef,
    environment: &impl Fn(&str) -> Option<OsString>,
) -> Result<IssueTask, IssueReadError> {
    match issue.tracker {
        IssueTracker::Linear => {
            let key = required(environment, linear::TOKEN_FIELD)?;
            linear::read(&http, linear::ENDPOINT, issue, &key).await
        }
        IssueTracker::Jira => {
            let access = jira::Access::from_environment(issue, environment)?;
            jira::read(&http, &access, issue).await
        }
        IssueTracker::GitHub | IssueTracker::Forge => Err(IssueReadError::new(
            "code-forge issues require an instance-scoped reader",
        )),
    }
}

fn required(
    environment: &dyn Fn(&str) -> Option<OsString>,
    name: &str,
) -> Result<String, IssueReadError> {
    optional(environment, name)?.ok_or_else(|| {
        IssueReadError::new(format!(
            "{name} is required to read this issue; set it in the shell"
        ))
    })
}

fn optional(
    environment: &dyn Fn(&str) -> Option<OsString>,
    name: &str,
) -> Result<Option<String>, IssueReadError> {
    let Some(value) = environment(name) else {
        return Ok(None);
    };
    let value = value
        .into_string()
        .map_err(|_| IssueReadError::new(format!("{name} is not valid UTF-8")))?;
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(IssueReadError::new(format!("{name} is malformed")));
    }
    Ok(Some(value.to_owned()))
}

/// Tracker text on one line: control characters become spaces.
fn one_line(value: &str) -> String {
    value.replace(|character: char| character.is_control(), " ")
}

/// Reading never waits for a rate limit; the person retries.
fn rate_limited(tracker: &str, retry_seconds: Option<u64>) -> IssueReadError {
    let retry = retry_seconds.map_or_else(
        || "later".to_owned(),
        |seconds| format!("in {seconds} seconds"),
    );
    IssueReadError::new(format!("{tracker} rate limit reached; try again {retry}"))
}

/// One bounded response: status, headers and a body of at most `MAX_RESPONSE_BYTES`.
pub(super) struct Reply {
    pub(super) status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    pub(super) fn json<T: serde::de::DeserializeOwned>(
        &self,
        what: &str,
    ) -> Result<T, IssueReadError> {
        serde_json::from_slice(&self.body)
            .map_err(|_| IssueReadError::new(format!("{what} returned an unexpected response")))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// `Retry-After` in seconds.
    fn retry_after(&self) -> Option<u64> {
        self.header("retry-after")
            .and_then(|value| value.parse().ok())
    }
}

pub(super) fn http_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("zeroshot/", env!("CARGO_PKG_VERSION")))
}

#[cfg(test)]
fn client() -> Result<reqwest::Client, IssueReadError> {
    http_builder()
        .build()
        .map_err(|_| IssueReadError::new("HTTP client is unavailable"))
}

pub(super) async fn send(
    request: reqwest::RequestBuilder,
    what: &str,
) -> Result<Reply, IssueReadError> {
    let response = request
        .send()
        .await
        .map_err(|error| transport(&format!("{what} could not be reached"), &error))?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body =
        bounded_body(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(|failure| match failure {
                BodyFailure::TooLarge => {
                    IssueReadError::new(format!("{what} response exceeds 2 MiB"))
                }
                BodyFailure::Transport { error, .. } => {
                    transport(&format!("{what} response could not be read"), &error)
                }
            })?;
    Ok(Reply {
        status,
        headers,
        body,
    })
}

/// The kind of transport failure only: reqwest messages can carry the URL.
fn transport(context: &str, error: &reqwest::Error) -> IssueReadError {
    let cause = if error.is_timeout() {
        "the request timed out"
    } else if error.is_connect() {
        "the connection failed"
    } else {
        "the request failed"
    };
    IssueReadError::new(format!("{context}: {cause}"))
}

#[cfg(test)]
#[path = "read/tests.rs"]
mod tests;
