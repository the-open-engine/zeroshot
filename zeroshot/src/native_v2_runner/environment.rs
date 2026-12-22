use super::*;

/// Runtime-only environment values. Debug output exposes names, never values.
#[derive(Clone)]
pub struct ResolvedEnvironment {
    pub(crate) mcp: Arc<[crate::harnesses::mcp::Server]>,
    values: Arc<BTreeMap<EnvironmentVariableName, String>>,
    refresh: Option<Arc<dyn RuntimeEnvironmentRefresh>>,
    source_git_credentials: Option<openengine_cluster_protocol::GitTransportCredentials>,
}

#[async_trait]
pub(crate) trait RuntimeEnvironmentRefresh: Send + Sync {
    async fn refresh(&self) -> Result<ResolvedEnvironment, EnvironmentRefreshError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum EnvironmentRefreshError {
    #[error("runtime environment refresh is temporarily unavailable")]
    Unavailable,
    #[error("runtime environment refresh was refused")]
    Refused,
    #[error("runtime environment refresh returned an invalid response")]
    InvalidResponse,
}

impl ResolvedEnvironment {
    pub fn exact(
        binding: &NodeRuntimeBinding,
        values: BTreeMap<EnvironmentVariableName, String>,
    ) -> Result<Self, EnvironmentResolutionError> {
        let declared = binding.declared_connections();
        if let Some(name) = declared
            .environment_names()
            .find(|name| !values.contains_key(*name))
        {
            return Err(EnvironmentResolutionError::Missing(name.clone()));
        }
        if let Some(name) = values.keys().find(|name| {
            !declared
                .environment_names()
                .any(|declared| declared == *name)
        }) {
            return Err(EnvironmentResolutionError::Undeclared(name.clone()));
        }
        Ok(Self {
            values: Arc::new(values),
            mcp: Arc::default(),
            refresh: None,
            source_git_credentials: None,
        })
    }

    pub(crate) fn with_variables(
        mut self,
        variables: &BTreeMap<EnvironmentVariableName, String>,
    ) -> Self {
        let values = Arc::make_mut(&mut self.values);
        for (name, value) in variables {
            values.entry(name.clone()).or_insert_with(|| value.clone());
        }
        self
    }

    #[must_use]
    pub fn get(&self, name: &EnvironmentVariableName) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    /// Private Git authority; this is excluded from provider/tool environment iteration.
    pub(crate) fn source_git_credentials(
        &self,
    ) -> Option<&openengine_cluster_protocol::GitTransportCredentials> {
        self.source_git_credentials.as_ref()
    }

    pub(crate) fn with_source_git_credentials(
        mut self,
        credentials: Option<openengine_cluster_protocol::GitTransportCredentials>,
    ) -> Self {
        self.source_git_credentials = credentials;
        self
    }

    pub(crate) fn can_refresh(&self) -> bool {
        self.refresh.is_some()
    }

    pub(crate) fn mcp_redactions(&self) -> impl Iterator<Item = &str> {
        self.mcp.iter().flat_map(|server| {
            std::iter::once(server.endpoint.url.as_str()).chain(server.endpoint.handle.as_deref())
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = (&EnvironmentVariableName, &str)> {
        self.values
            .iter()
            .map(|(name, value)| (name, value.as_str()))
    }
}

pub(super) fn with_refresh(
    mut environment: ResolvedEnvironment,
    refresh: Arc<dyn RuntimeEnvironmentRefresh>,
) -> ResolvedEnvironment {
    environment.refresh = Some(refresh);
    environment
}

pub(super) async fn refreshed(
    environment: &ResolvedEnvironment,
) -> Result<ResolvedEnvironment, EnvironmentRefreshError> {
    match &environment.refresh {
        Some(refresh) => {
            let mut next = refresh.refresh().await?;
            next.mcp = environment.mcp.clone();
            Ok(next)
        }
        None => Ok(environment.clone()),
    }
}

impl fmt::Debug for ResolvedEnvironment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedEnvironment")
            .field("names", &self.values.keys().collect::<Vec<_>>())
            .field("values", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EnvironmentResolutionError {
    #[error("declared environment variable {0} was not resolved")]
    Missing(EnvironmentVariableName),
    #[error("environment variable {0} was not declared by the node")]
    Undeclared(EnvironmentVariableName),
}
