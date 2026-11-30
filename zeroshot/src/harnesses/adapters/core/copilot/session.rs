use async_trait::async_trait;
use openengine_cluster_protocol::WorkerOutcome;
use tokio::sync::Mutex;
use crate::native_v2_capsule::provider_process::{ProviderSessionCore, impl_provider_node_session};
use crate::native_v2_runner::{DriverControl, DriverInvocation, NodeDriver, NodeRunnerError};
use super::CopilotAdapter;

pub(super) struct CopilotSession {
    pub(super) core: ProviderSessionCore,
    pub(super) id: Mutex<Option<String>>,
}

impl_provider_node_session!(CopilotSession);

crate::native_v2_capsule::provider_process::impl_provider_session_factory!(
    CopilotAdapter,
    CopilotSession {
        core: ProviderSessionCore::new(),
        id: Mutex::new(None)
    },
    super::conversation::FORMAT
);

#[async_trait]
impl NodeDriver for CopilotAdapter {
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let invocation = self.memory_invocation(invocation);
        let session = crate::native_v2_capsule::provider_process::invocation_session::<
            CopilotSession,
        >(&invocation)?;
        self.run_turn(&invocation, session, &control)
            .await
            .map_err(|error| {
                crate::harnesses::native_config::context_error(&invocation, "copilot", error)
            })
    }
}
