//! Native World reads reuse the CLI's read-only local services, without launching a CLI.
use zeroshot_engine::native_v2_cli::{
    CliSubscription, CliSubscriptionItem, NativeV2CliBackend, RunHistoryCommand, RunSelector,
    local::{LocalCliBackend, LocalControllerMode},
};
use openengine_cluster_protocol::{
    Cursor, RunCheckpointsParams, RunId, RunListParams, RunLogsParams, RunStatusParams,
};
use serde::Serialize;
use serde_json::Value;
use zeroshot_world_cli::zeroshot_world_core::{
    error::{Result, WorldError},
    feeds::{DiscoveryOutcome, Listing, RunFeed},
    world::schema::RunDiscoveryReason,
};

#[derive(Default)]
struct LogTail {
    after: Option<Cursor>,
    recent: std::collections::VecDeque<openengine_cluster_protocol::RunLogEventNotification>,
}

pub struct NativeRunFeed {
    backend: LocalCliBackend,
    runtime: tokio::runtime::Handle,
    logs: std::sync::Mutex<
        std::collections::BTreeMap<String, std::sync::Arc<std::sync::Mutex<LogTail>>>,
    >,
}

impl NativeRunFeed {
    pub fn new(backend: LocalCliBackend, runtime: tokio::runtime::Handle) -> Self {
        Self {
            backend,
            runtime,
            logs: Default::default(),
        }
    }

    fn history_read(&self, id: &str, after: Option<&str>, definition: bool) -> Result<Value> {
        self.runtime
            .block_on(self.backend.run_history(RunHistoryCommand {
                run: RunSelector {
                    part_id: None,
                    controller: LocalControllerMode::Detached,
                    target: None,
                    run_id: RunId::new(id),
                },
                after: after.map(Cursor::new),
                definition,
            }))
            .map_err(external)
    }
}

fn external(error: impl std::fmt::Display) -> WorldError {
    WorldError::External(error.to_string())
}
fn value(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(Into::into)
}

impl RunFeed for NativeRunFeed {
    fn source(&self) -> &str {
        "local"
    }
    fn list(&self) -> Listing {
        match self
            .runtime
            .block_on(self.backend.run_list(None, RunListParams::default()))
        {
            Ok(result) => match serde_json::to_value(result)
                .ok()
                .and_then(|v| v["runs"].as_array().cloned())
            {
                Some(runs) => Listing {
                    runs: Some(runs),
                    outcome: DiscoveryOutcome::Ready,
                },
                None => Listing {
                    runs: None,
                    outcome: DiscoveryOutcome::Failed(RunDiscoveryReason::BadOutput),
                },
            },
            Err(_) => Listing {
                runs: None,
                outcome: DiscoveryOutcome::Failed(RunDiscoveryReason::ExitFailed),
            },
        }
    }
    fn status(&self, id: &str) -> Result<Value> {
        value(
            self.runtime
                .block_on(
                    self.backend
                        .run_status(None, RunStatusParams::new(RunId::new(id))),
                )
                .map_err(external)?,
        )
    }
    fn definition(&self, id: &str) -> Result<Value> {
        self.history_read(id, None, true)
    }
    fn history(&self, id: &str, after: Option<&str>) -> Result<Value> {
        self.history_read(id, after, false)
    }
    fn logs(&self, id: &str, _cursor: &str) -> Result<Vec<Value>> {
        let tail = self
            .logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(id.to_owned())
            .or_default()
            .clone();
        let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
        self.runtime.block_on(async {
            let mut params = RunLogsParams::new(RunId::new(id));
            params.from_cursor = tail.after.clone();
            let mut logs = match self.backend.run_logs(None, params).await {
                Ok(logs) => logs,
                Err(error) => {
                    if matches!(
                        error,
                        zeroshot_engine::native_v2_cli::NativeV2CliError::HistoryReset
                    ) {
                        tail.after = None;
                        tail.recent.clear();
                    }
                    return Err(external(error));
                }
            };
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(750);
            loop {
                match tokio::time::timeout_at(deadline, logs.next()).await {
                    Ok(Ok(Some(CliSubscriptionItem::Event(event)))) => {
                        tail.after = Some(event.cursor.clone());
                        tail.recent.push_back(event);
                        if tail.recent.len() > 60 {
                            tail.recent.pop_front();
                        }
                    }
                    Ok(Ok(Some(CliSubscriptionItem::Closed {
                        reason: openengine_cluster_protocol::SubscriptionCloseReason::HistoryReset,
                    }))) => {
                        tail.after = None;
                        tail.recent.clear();
                        break;
                    }
                    Ok(Err(error)) => return Err(external(error)),
                    _ => break,
                }
            }
            tail.recent.iter().map(value).collect()
        })
    }
    fn checkpoints(&self, id: &str) -> Result<Value> {
        value(
            self.runtime
                .block_on(
                    self.backend
                        .run_checkpoints(None, RunCheckpointsParams::new(RunId::new(id))),
                )
                .map_err(external)?,
        )
    }
}
