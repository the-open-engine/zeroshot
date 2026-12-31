//! Optional management operations on the named controller. Keep these separate
//! from the workload protocol offered by an execution runner.
use openengine_cluster_protocol::RunProfileScope;
use serde_json::Value;
use uuid::Uuid;

use super::SavedEnvironment;

#[derive(Clone, Debug, Eq, PartialEq, clap::Args)]
pub struct ManagementOptions {
    /// Hosted target with management support. Uses your existing human login.
    #[arg(long, default_value = "platform", value_name = "NAME")]
    pub target: String,
    /// Write the result as JSON.
    #[arg(long)]
    pub json: bool,
}

pub enum ManagementRequest {
    Runners,
    Register(Value),
    SetRunner {
        id: Uuid,
        hours: Option<i32>,
    },
    Rotate(Uuid),
    Revoke(Uuid),
    Resolve {
        target: Uuid,
        run: Uuid,
    },
    Environments(RunProfileScope),
    Environment(SavedEnvironment),
    SaveEnvironment {
        scope: RunProfileScope,
        body: Value,
    },
    RemoveEnvironment {
        environment: SavedEnvironment,
        revision: Uuid,
    },
}

/// Never derive Debug or Serialize here. A successful enrollment contains
/// a one-use credential, disclosed only by that command's output renderer.
pub struct ManagementResponse {
    pub origin: String,
    pub body: Value,
}
