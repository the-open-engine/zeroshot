use super::*;
use crate::native_v2_issue_delivery::access::{self, ResourceConnection};
use crate::source_code_provider::adapters::core::{self, GhCliAuthorityConfig, network::ForgeNetwork};

/// Named connections construct authority from the exact values resolved for this execution.
pub enum CommentAuthority {
    Fixed(Arc<dyn SourceCommentAuthority>),
    Named {
        config: GhCliAuthorityConfig,
        network: BTreeMap<String, String>,
    },
}
impl CommentAuthority {
    pub(crate) fn select(
        config: GhCliAuthorityConfig,
        network: &BTreeMap<String, String>,
        admitted: &crate::native_v2_contract::AdmittedRun,
    ) -> Result<Self, NodeRunnerError> {
        if crate::native_v2_admission::named_comment(&admitted.runtime)
            .map_err(|e| failure(e.to_string()))?
        {
            let network = core::network::NETWORK_FIELDS
                .iter()
                .filter_map(|&name| network.get(name).map(|v| (name.to_owned(), v.clone())))
                .collect();
            return Ok(Self::Named { config, network });
        }
        let input = crate::native_v2_admission::admitted_comment_input(admitted)
            .map_err(|e| failure(e.to_string()))?
            .ok_or(NodeRunnerError::InvalidRole)?;
        core::comment_authority_with_network(config, &input.destination, Some(network))
            .map(Self::Fixed)
            .map_err(|e| failure(e.to_string()))
    }
}

pub(crate) struct CommentDriver {
    pub config: NativeV2CommentDeliveryConfig,
    pub authority: CommentAuthority,
    pub store: Arc<dyn CommentPublicationStore>,
    pub token: Option<Arc<str>>,
    pub token_file: Option<TrustedGitHubTokenFile>,
}
impl CommentDriver {
    fn publisher(
        &self,
        invocation: &DriverInvocation,
    ) -> Result<NativeV2CommentDeliveryAdapter, NodeRunnerError> {
        let named = access::named(&invocation.node.binding)?;
        let authority = match (&self.authority, named) {
            (CommentAuthority::Fixed(authority), false) => {
                return Ok(NativeV2CommentDeliveryAdapter::new(
                    self.config.clone(),
                    authority.clone(),
                    self.store.clone(),
                )
                .with_trusted_github_token(self.token.clone())
                .with_trusted_github_token_file(self.token_file.clone()));
            }
            (CommentAuthority::Named { config, network }, true) => {
                let connection = ResourceConnection::new(&invocation.environment)?;
                let url = connection.url(&self.config.expected_url)?;
                if connection.tracker() {
                    let tracker = crate::issue_tracker::write::TrackerApi::new(
                        connection.provider.as_str(),
                        connection.base.as_str(),
                        &invocation.environment,
                        ForgeNetwork::from_snapshot(network),
                    )
                    .map_err(|e| failure(e.to_string()))?;
                    // The actor lookup uses credentials. Check the target provider and tenant first.
                    let dest = tracker
                        .resolve_destination(&url)
                        .map_err(|e| failure(e.to_string()))?
                        .ok_or_else(|| failure("invalid tracker destination"))?;
                    (Arc::new(tracker) as Arc<dyn SourceCommentAuthority>, dest)
                } else {
                    let dest =
                        core::discussion_at(&url, connection.provider.as_str(), &connection.base)
                            .map_err(|e| failure(e.to_string()))?;
                    let authority =
                        core::comment_authority_with_network(config.clone(), &dest, Some(network))
                            .map_err(|e| failure(e.to_string()))?;
                    (authority, dest)
                }
            }
            _ => {
                return Err(failure(
                    "comment authority differs from the declared connection",
                ));
            }
        };
        if let Some(scope) = &self.config.expected_review_scope {
            core::validate_comment_review_scope(&authority.1, scope)
                .map_err(|e| failure(e.to_string()))?;
        }
        let mut publisher = NativeV2CommentDeliveryAdapter::new(
            self.config.clone(),
            authority.0,
            self.store.clone(),
        );
        publisher.destination = Some(authority.1);
        Ok(publisher)
    }
}
#[async_trait]
impl NodeDriver for CommentDriver {
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let publisher = self.publisher(&invocation)?;
        let named = publisher.destination.as_ref();
        if named.is_some()
            && !matches!(&invocation.response,crate::native_v2_runner::NodeResponseContract::Verifier{output,..} if Some(output)==comment_result_schema().ok().as_ref())
        {
            return Err(failure(
                "named comments require a destinationBinding-capable output contract",
            ));
        }
        let mut result = publisher.run(invocation, control).await?;
        if let (Some(dest), WorkerOutcome::Verifier { output, .. }) = (named, &mut result) {
            output["receipt"]["destinationBinding"] = json!({"requestedUrl":self.config.expected_url,"provider":dest.provider.id().as_str(),"baseUrl":dest.base_url});
        }
        Ok(result)
    }
}
#[async_trait]
impl SessionFactory for CommentDriver {
    async fn open(
        &self,
        invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        open_comment_session(invocation)
    }
}
