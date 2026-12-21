//! One named connection supplies both installation metadata and credentials for a delivery node.
use openengine_cluster_protocol::{NodeRuntimeBinding, SourceForgeIdentity, SourceRepositoryId};
use crate::native_v2_runner::{NodeRunnerError, ResolvedEnvironment};
use super::failure;

pub(crate) fn named(binding: &NodeRuntimeBinding) -> Result<bool, NodeRunnerError> {
    let connections = binding.declared_connections();
    let resource = binding.uses_resource_connection();
    if resource {
        let mut connections = connections.iter();
        let (_, fields) = connections.next().expect("resource field present");
        if connections.next().is_some()
            || !["RESOURCE_PROVIDER", "RESOURCE_BASE_URL"]
                .iter()
                .all(|f| fields.iter().any(|v| v.as_str() == *f))
        {
            return Err(failure(
                "resource delivery requires provider, base URL and credentials from one named connection",
            ));
        }
    }
    Ok(resource)
}

pub(crate) use crate::issue_tracker::installation::ResourceConnection;
impl ResourceConnection {
    pub(crate) fn new(env: &ResolvedEnvironment) -> Result<Self, NodeRunnerError> {
        Self::from_fields(|name| {
            env.iter()
                .find_map(|(k, v)| (k.as_str() == name).then_some(v))
        })
        .map_err(failure)
    }
    pub(crate) fn url(&self, url: &str) -> Result<String, NodeRunnerError> {
        self.canonical_url(url).map_err(failure)
    }
    pub(crate) fn identity(
        &self,
        repository: &str,
    ) -> Result<SourceForgeIdentity, NodeRunnerError> {
        Ok(SourceForgeIdentity {
            provider: self.provider.clone(),
            base_url: Some(self.base.clone()),
            repository: SourceRepositoryId::new(repository)
                .map_err(|_| failure("invalid resource container"))?,
        })
    }
    pub(crate) fn tracker(&self) -> bool {
        matches!(
            self.provider.as_str(),
            crate::issue_tracker::write::JIRA | crate::issue_tracker::write::LINEAR
        )
    }
}

pub(crate) fn tracker_comment(
    url: &str,
) -> Option<crate::source_code_provider::SourceCommentDestination> {
    let issue = crate::issue_tracker::parse_issue_url(url).ok()?;
    crate::issue_tracker::write::comment_destination(&issue)
}

pub(crate) fn validate_url(value: &str) -> Result<(), NodeRunnerError> {
    crate::issue_tracker::installation::parse_web_url(value)
        .map(|_| ())
        .map_err(failure)
}
