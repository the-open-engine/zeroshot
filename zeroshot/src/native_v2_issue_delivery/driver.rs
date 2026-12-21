use super::*;
use access::ResourceConnection;

pub(crate) struct IssueDriver {
    lineage: openengine_cluster_protocol::RunId,
    pub(super) source: Option<SourceForgeIdentity>,
    network: ForgeNetwork,
    store: Arc<dyn IssuePublicationStore>,
    serial: Arc<Mutex<Option<Instant>>>,
}
impl IssueDriver {
    pub(crate) fn new(
        admitted: &AdmittedRun,
        store: Arc<dyn IssuePublicationStore>,
        network: ForgeNetwork,
        lineage: &openengine_cluster_protocol::RunId,
    ) -> Self {
        Self {
            lineage: lineage.clone(),
            source: admitted
                .source
                .as_ref()
                .and_then(crate::source_code_provider::adapters::core::source_forge),
            network,
            store,
            serial: Default::default(),
        }
    }
    fn named_api(
        &self,
        invocation: &mut DriverInvocation,
    ) -> Result<(SourceForgeIdentity, IssueApi), NodeRunnerError> {
        let conn = ResourceConnection::new(&invocation.environment)?;
        let NodeRuntimeBinding::IssueDelivery {
            destinations: Some(urls),
            ..
        } = &mut invocation.node.binding
        else {
            return Err(failure(
                "named issue connections require explicit destinations",
            ));
        };
        let mut first = None;
        for url in urls {
            *url = conn.url(url)?;
            let d = destination::named_container(url, conn.provider.as_str(), &conn.base)?;
            first.get_or_insert(d.repository);
        }
        if let Some(items) = invocation
            .node
            .input
            .get_mut("issues")
            .and_then(Value::as_array_mut)
        {
            for entry in items {
                if let Some(url) = entry.get("url").and_then(Value::as_str) {
                    entry["url"] = Value::String(conn.url(url)?);
                }
            }
        }
        let Some(repository) = first else {
            return Err(failure("no issue destinations granted"));
        };
        let forge = conn.identity(&repository)?;
        let api = if conn.tracker() {
            let tracker = crate::issue_tracker::write::TrackerApi::new(
                conn.provider.as_str(),
                conn.base.as_str(),
                &invocation.environment,
                self.network.clone(),
            )
            .map_err(|e| failure(e.to_string()))?;
            IssueApi::with_tracker(&forge, self.network.clone(), tracker)
        } else {
            IssueApi::new(&forge, self.network.clone())
        }
        .map_err(failure)?;
        Ok((forge, api))
    }
}
#[async_trait]
impl NodeDriver for IssueDriver {
    async fn run(
        &self,
        mut invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        validate_invocation(&invocation)?;
        if matches!(&invocation.node.binding,NodeRuntimeBinding::IssueDelivery{destinations:Some(d),..} if d.is_empty())
            && invocation.node.input == json!({"issues":[]})
        {
            return Ok(outcome(Vec::new()));
        }
        let (forge, api) = if access::named(&invocation.node.binding)? {
            self.named_api(&mut invocation)?
        } else {
            let forge = self.source.clone().ok_or_else(|| {
                failure("issue delivery requires a source forge or a named resource connection")
            })?;
            let api = IssueApi::new(&forge, self.network.clone()).map_err(failure)?;
            (forge, api)
        };
        IssueDeliveryAdapter {
            lineage: self.lineage.clone(),
            forge,
            api,
            store: self.store.clone(),
            serial: self.serial.clone(),
        }
        .run(invocation, control)
        .await
    }
}
#[async_trait]
impl SessionFactory for IssueDriver {
    async fn open(
        &self,
        invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        open_issue_session(invocation)
    }
}
