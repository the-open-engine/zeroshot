//! Local World observation reuses the CLI's guarded, read-only engine services in process.
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    sync::Mutex,
    time::Duration,
};
use openengine_cluster_protocol::{
    Cursor, RunId, RunListParams, RunLogEventNotification, RunLogsParams, RunStatusParams,
    RunWatchParams,
};
use serde::Serialize;
use serde_json::Value;
use zeroshot_engine::native_v2_cli::{
    CliSubscription, CliSubscriptionItem, NativeV2CliBackend, NativeV2CliError, RunHistoryCommand,
    RunSelector,
    local::{LocalCliBackend, LocalControllerMode},
};
use zeroshot_world_cli::zeroshot_world_core::{
    feeds::{DiscoveryOutcome, Listing, RunFeed},
    world::schema::RunDiscoveryReason,
};

const RECENT_LOG_LIMIT: usize = 60;
const CACHED_LOG_RUNS: usize = 64;

#[derive(Default)]
struct CachedRunLogs {
    cursor: Option<Cursor>,
    recent: VecDeque<Value>,
}

struct LogBatch {
    cursor: Option<Cursor>,
    records: Vec<Value>,
    reset: bool,
}

#[derive(Default)]
struct LogTailCache {
    runs: HashMap<String, CachedRunLogs>,
    order: VecDeque<String>,
}

impl LogTailCache {
    fn cursor(&self, id: &str) -> Option<Cursor> {
        self.runs.get(id).and_then(|entry| entry.cursor.clone())
    }

    fn recent(&self, id: &str) -> Vec<Value> {
        self.runs
            .get(id)
            .map(|entry| entry.recent.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn merge(&mut self, id: &str, update: LogBatch) -> Vec<Value> {
        if let Some(pos) = self.order.iter().position(|existing| existing == id) {
            self.order.remove(pos);
        } else {
            while self.runs.len() >= CACHED_LOG_RUNS {
                if let Some(oldest) = self.order.pop_front() {
                    self.runs.remove(&oldest);
                } else {
                    break;
                }
            }
        }
        self.order.push_back(id.to_owned());
        let entry = self.runs.entry(id.to_owned()).or_default();
        if update.reset {
            entry.recent.clear();
            entry.cursor = None;
        }
        if let Some(cursor) = update.cursor {
            entry.cursor = Some(cursor);
        }
        for record in update.records {
            if entry.recent.len() == RECENT_LOG_LIMIT {
                entry.recent.pop_front();
            }
            entry.recent.push_back(record);
        }
        entry.recent.iter().cloned().collect()
    }
}

pub(crate) struct LocalRunFeed {
    backend: LocalCliBackend,
    runtime: tokio::runtime::Handle,
    log_cache: Mutex<LogTailCache>,
}

impl LocalRunFeed {
    pub(crate) fn production() -> Result<Self, NativeV2CliError> {
        Ok(Self {
            backend: LocalCliBackend::production()?,
            runtime: tokio::runtime::Handle::current(),
            log_cache: Mutex::new(LogTailCache::default()),
        })
    }
    fn read<T: Serialize>(
        &self,
        read: impl Future<Output = Result<T, NativeV2CliError>>,
    ) -> Option<Value> {
        self.runtime
            .block_on(read)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
    }
    fn history_read(&self, id: &str, after: Option<&str>, definition: bool) -> Option<Value> {
        self.read(self.backend.run_history(RunHistoryCommand {
            run: RunSelector {
                run_id: RunId::new(id),
                part_id: None,
                target: None,
                controller: LocalControllerMode::Detached,
            },
            after: after.map(Cursor::new),
            definition,
        }))
    }
}

async fn drain_recent_logs(
    mut subscription: impl CliSubscription<RunLogEventNotification>,
    millis: u64,
) -> (Option<Cursor>, Vec<Value>) {
    let mut events = VecDeque::with_capacity(RECENT_LOG_LIMIT);
    let mut last_cursor = None;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(millis);
    while let Ok(Ok(Some(CliSubscriptionItem::Event(event)))) =
        tokio::time::timeout_at(deadline, subscription.next()).await
    {
        last_cursor = Some(event.cursor.clone());
        if events.len() == RECENT_LOG_LIMIT {
            events.pop_front();
        }
        events.push_back(event);
    }
    let records = events
        .into_iter()
        .filter_map(|event| serde_json::to_value(event).ok())
        .collect();
    (last_cursor, records)
}

async fn drain<E: Serialize>(mut subscription: impl CliSubscription<E>, millis: u64) -> Vec<Value> {
    let mut events = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(millis);
    while let Ok(Ok(Some(CliSubscriptionItem::Event(event)))) =
        tokio::time::timeout_at(deadline, subscription.next()).await
    {
        if let Ok(value) = serde_json::to_value(event) {
            events.push(value);
        }
    }
    events
}

impl RunFeed for LocalRunFeed {
    fn checkpoints(&self, id: &str) -> Option<Value> {
        let payload = self.read(self.backend.run_checkpoints(
            None,
            openengine_cluster_protocol::RunCheckpointsParams::new(RunId::new(id)),
        ))?;
        let items = payload["checkpoints"]
            .as_array()
            .or_else(|| payload["items"].as_array())
            .map(Vec::as_slice)
            .unwrap_or_default();
        Some(
            zeroshot_world_cli::zeroshot_world_core::repo::settlement::summarize_checkpoints(items),
        )
    }

    fn list(&self) -> Listing {
        match self
            .runtime
            .block_on(self.backend.run_list(None, RunListParams {}))
        {
            Ok(list) => Listing {
                runs: serde_json::to_value(list)
                    .ok()
                    .and_then(|v| v["runs"].as_array().cloned()),
                outcome: DiscoveryOutcome::Ready,
            },
            Err(_) => Listing {
                runs: None,
                outcome: DiscoveryOutcome::Failed(RunDiscoveryReason::ExitFailed),
            },
        }
    }
    fn status(&self, id: &str) -> Option<Value> {
        self.read(
            self.backend
                .run_status(None, RunStatusParams::new(RunId::new(id))),
        )
    }
    fn definition(&self, id: &str) -> Option<Value> {
        self.history_read(id, None, true)
    }
    fn history(&self, id: &str, after: Option<&str>) -> Option<Value> {
        self.history_read(id, after, false)
    }
    fn watch(&self, run: &Value) -> Vec<Value> {
        let id = run["runId"].as_str().unwrap_or_default();
        self.runtime.block_on(async {
            let params = RunWatchParams::new(RunId::new(id));
            match self.backend.run_watch(None, params).await {
                Ok(subscription) => {
                    drain(
                        subscription,
                        if run["status"]["phase"] == "finished" {
                            4000
                        } else {
                            750
                        },
                    )
                    .await
                }
                Err(_) => vec![],
            }
        })
    }
    fn logs(&self, id: &str) -> Vec<Value> {
        let saved_cursor = self
            .log_cache
            .lock()
            .ok()
            .and_then(|cache| cache.cursor(id));
        let batch = self.runtime.block_on(async {
            let mut params = RunLogsParams::new(RunId::new(id));
            params.from_cursor = saved_cursor.clone();
            match self.backend.run_logs(None, params).await {
                Ok(subscription) => {
                    let (cursor, records) = drain_recent_logs(subscription, 4000).await;
                    Some(LogBatch {
                        cursor,
                        records,
                        reset: false,
                    })
                }
                Err(_) if saved_cursor.is_some() => {
                    let params = RunLogsParams::new(RunId::new(id));
                    let subscription = self.backend.run_logs(None, params).await.ok()?;
                    let (cursor, records) = drain_recent_logs(subscription, 4000).await;
                    Some(LogBatch {
                        cursor,
                        records,
                        reset: true,
                    })
                }
                Err(_) => None,
            }
        });
        let Ok(mut cache) = self.log_cache.lock() else {
            return batch.map(|update| update.records).unwrap_or_default();
        };
        match batch {
            Some(update) => cache.merge(id, update),
            None => cache.recent(id),
        }
    }
}

#[cfg(test)]
mod tests;
