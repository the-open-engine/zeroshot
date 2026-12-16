//! Read-only run data supplied by the embedding application or the standalone CLI.
use crate::host::{Host, default_host, run_strings};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

use super::{Listing, RunTarget, run_discovery, zeroshot_logs};

const CACHED_LOG_RUNS: usize = 64;

#[derive(Default)]
struct CachedLogs {
    cursor: Option<String>,
    recent: VecDeque<Value>,
}

struct LogBatch {
    cursor: Option<String>,
    records: Vec<Value>,
    reset: bool,
}

#[derive(Default)]
struct LogTailCache {
    runs: HashMap<String, CachedLogs>,
    order: VecDeque<String>,
}

impl LogTailCache {
    fn cursor(&self, id: &str) -> Option<String> {
        self.runs.get(id).and_then(|entry| entry.cursor.clone())
    }

    fn recent(&self, id: &str) -> Vec<Value> {
        self.runs
            .get(id)
            .map(|entry| entry.recent.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn clear(&mut self, id: &str) {
        self.runs.remove(id);
        if let Some(pos) = self.order.iter().position(|existing| existing == id) {
            self.order.remove(pos);
        }
    }

    fn merge(&mut self, id: &str, batch: LogBatch) -> Vec<Value> {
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
        if batch.reset {
            entry.recent.clear();
            entry.cursor = None;
        }
        if let Some(next_cursor) = batch.cursor {
            entry.cursor = Some(next_cursor);
        }
        for record in batch.records {
            if entry.recent.len() == zeroshot_logs::RECENT_LOG_LIMIT {
                entry.recent.pop_front();
            }
            entry.recent.push_back(record);
        }
        entry.recent.iter().cloned().collect()
    }
}

/// Providers return the same public run records used by the CLI. Core owns their
/// bounded activity/graph/timeline projection and never opens a provider's ledger.
pub trait RunFeed: Send + Sync {
    fn cache_dir(&self, local: std::path::PathBuf) -> std::path::PathBuf {
        local
    }
    fn checkpoints(&self, _id: &str) -> Option<Value> {
        None
    }
    fn list(&self) -> Listing;
    fn status(&self, id: &str) -> Option<Value>;
    fn definition(&self, id: &str) -> Option<Value>;
    fn history(&self, id: &str, after: Option<&str>) -> Option<Value>;
    fn watch(&self, run: &Value) -> Vec<Value>;
    /// Bounded replay of recent safe log records; run cursors remain opaque.
    fn logs(&self, id: &str) -> Vec<Value>;
}

/// Standalone World uses the installed CLI, with optional target routing.
#[derive(Default)]
pub struct CliRunFeed {
    target: RunTarget,
    log_cache: Mutex<LogTailCache>,
}

impl CliRunFeed {
    pub fn new(target: RunTarget) -> Self {
        Self {
            target,
            log_cache: Mutex::new(LogTailCache::default()),
        }
    }

    fn logs_on(&self, id: &str, host: &dyn Host) -> Vec<Value> {
        let saved_cursor = self.log_cache.lock().cursor(id);
        let target = self.target.on(host);
        match zeroshot_logs::try_logs_after(id, saved_cursor.as_deref(), &target) {
            Some((cursor, records)) => self.log_cache.lock().merge(
                id,
                LogBatch {
                    cursor,
                    records,
                    reset: false,
                },
            ),
            None if saved_cursor.is_some() => {
                match zeroshot_logs::try_logs_after(id, None, &target) {
                    Some((cursor, records)) => self.log_cache.lock().merge(
                        id,
                        LogBatch {
                            cursor,
                            records,
                            reset: true,
                        },
                    ),
                    None => {
                        self.log_cache.lock().clear(id);
                        Vec::new()
                    }
                }
            }
            None => self.log_cache.lock().recent(id),
        }
    }
}

/// Borrowed CLI transport also keeps existing host-injected APIs usable in tests.
pub(crate) struct HostRunFeed<'a>(pub &'a dyn Host);

impl RunFeed for CliRunFeed {
    fn checkpoints(&self, id: &str) -> Option<Value> {
        HostRunFeed(&self.target.on(default_host())).checkpoints(id)
    }
    fn cache_dir(&self, local: std::path::PathBuf) -> std::path::PathBuf {
        self.target.cache_dir(local)
    }
    fn list(&self) -> Listing {
        HostRunFeed(&self.target.on(default_host())).list()
    }
    fn status(&self, id: &str) -> Option<Value> {
        HostRunFeed(&self.target.on(default_host())).status(id)
    }
    fn definition(&self, id: &str) -> Option<Value> {
        HostRunFeed(&self.target.on(default_host())).definition(id)
    }
    fn history(&self, id: &str, after: Option<&str>) -> Option<Value> {
        HostRunFeed(&self.target.on(default_host())).history(id, after)
    }
    fn watch(&self, run: &Value) -> Vec<Value> {
        HostRunFeed(&self.target.on(default_host())).watch(run)
    }
    fn logs(&self, id: &str) -> Vec<Value> {
        self.logs_on(id, default_host())
    }
}

impl RunFeed for HostRunFeed<'_> {
    fn checkpoints(&self, id: &str) -> Option<Value> {
        Some(crate::repo::settlement::checkpoint_summary(id, self.0))
    }
    fn list(&self) -> Listing {
        run_discovery::discover(self.0, 60)
    }
    fn status(&self, id: &str) -> Option<Value> {
        zeroshot_logs::run_status(id, 60, self.0)
    }
    fn definition(&self, id: &str) -> Option<Value> {
        zeroshot_logs::query(self.0, &["zeroshot", "history", id, "--definition"], 1)
    }
    fn history(&self, id: &str, after: Option<&str>) -> Option<Value> {
        let mut args = vec!["zeroshot", "history", id];
        if let Some(after) = after {
            args.extend(["--after", after]);
        }
        zeroshot_logs::query(self.0, &args, 1)
    }
    fn watch(&self, run: &Value) -> Vec<Value> {
        let id = run["runId"].as_str().unwrap_or_default();
        self.0
            .stream_lines(
                &run_strings(&["zeroshot", "watch", id]),
                if crate::host::phase(run) == Some("finished") {
                    4000
                } else {
                    750
                },
                false,
            )
            .iter()
            .filter_map(|s| serde_json::from_str(s).ok())
            .filter(Value::is_object)
            .collect()
    }
    fn logs(&self, id: &str) -> Vec<Value> {
        zeroshot_logs::logs_with_host(id, self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::CmdResult;
    use serde_json::json;
    use std::path::Path;
    use time::OffsetDateTime;

    struct RecordingHost {
        commands: Mutex<Vec<Vec<String>>>,
        batches: Mutex<VecDeque<Option<Vec<String>>>>,
    }

    impl Host for RecordingHost {
        fn now(&self) -> OffsetDateTime {
            OffsetDateTime::UNIX_EPOCH
        }

        fn run(&self, _: &[String], _: Option<&Path>, _: u64, _: Option<&str>) -> CmdResult {
            CmdResult {
                code: 1,
                out: String::new(),
                err: "unused".into(),
            }
        }

        fn stream_lines(&self, command: &[String], _: u64, _: bool) -> Vec<String> {
            self.commands.lock().push(command.to_vec());
            self.batches
                .lock()
                .pop_front()
                .flatten()
                .unwrap_or_default()
        }

        fn try_stream_tail_lines(
            &self,
            command: &[String],
            _: u64,
            limit: usize,
        ) -> Option<Vec<String>> {
            self.commands.lock().push(command.to_vec());
            let mut lines = self.batches.lock().pop_front()??;
            lines.drain(..lines.len().saturating_sub(limit));
            Some(lines)
        }
    }

    #[test]
    fn cli_run_feed_logs_caches_cursor_and_keeps_bounded_tail() {
        let first_batch: Vec<String> = (1..=70)
            .map(|i| {
                json!({
                    "cursor": format!("c:{i}"),
                    "timestamp": 1_725_000_000_000i64 + i,
                    "record": { "message": format!("line {i}") }
                })
                .to_string()
            })
            .collect();
        let second_batch = vec![
            json!({
                "cursor": "c:71",
                "timestamp": 1_725_000_000_071i64,
                "record": { "message": "line 71" }
            })
            .to_string(),
        ];
        let host = RecordingHost {
            commands: Mutex::new(Vec::new()),
            batches: Mutex::new(VecDeque::from([
                Some(first_batch),
                Some(second_batch),
                Some(Vec::new()),
            ])),
        };
        let feed = CliRunFeed::default();

        let initial = feed.logs_on("run-1", &host);
        assert_eq!(initial.len(), zeroshot_logs::RECENT_LOG_LIMIT);
        assert_eq!(initial[0]["record"]["message"], "line 11");
        assert_eq!(initial[59]["record"]["message"], "line 70");

        let refreshed = feed.logs_on("run-1", &host);
        assert_eq!(refreshed.len(), zeroshot_logs::RECENT_LOG_LIMIT);
        assert_eq!(refreshed[0]["record"]["message"], "line 12");
        assert_eq!(refreshed[59]["record"]["message"], "line 71");

        let idle = feed.logs_on("run-1", &host);
        assert_eq!(idle.len(), zeroshot_logs::RECENT_LOG_LIMIT);
        assert_eq!(idle[59]["record"]["message"], "line 71");

        let commands = host.commands.lock();
        assert_eq!(commands[0], ["zeroshot", "logs", "run-1"]);
        assert_eq!(
            commands[1],
            ["zeroshot", "logs", "run-1", "--after", "c:70"]
        );
        assert_eq!(
            commands[2],
            ["zeroshot", "logs", "run-1", "--after", "c:71"]
        );
    }

    #[test]
    fn cli_run_feed_logs_resets_and_retries_after_rejected_cursor() {
        let initial_batch = vec![
            json!({
                "cursor": "c:10",
                "timestamp": 1_725_000_000_010i64,
                "record": { "message": "old line" }
            })
            .to_string(),
        ];
        let rewound_batch = vec![
            json!({
                "cursor": "c:2",
                "timestamp": 1_725_000_000_020i64,
                "record": { "message": "rewound line" }
            })
            .to_string(),
        ];
        let followup_batch = vec![
            json!({
                "cursor": "c:3",
                "timestamp": 1_725_000_000_030i64,
                "record": { "message": "after rewind" }
            })
            .to_string(),
        ];
        let host = RecordingHost {
            commands: Mutex::new(Vec::new()),
            batches: Mutex::new(VecDeque::from([
                Some(initial_batch),
                None,
                Some(rewound_batch),
                Some(followup_batch),
            ])),
        };
        let feed = CliRunFeed::default();

        let first = feed.logs_on("run-1", &host);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["record"]["message"], "old line");

        let recovered = feed.logs_on("run-1", &host);
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0]["record"]["message"], "rewound line");

        let next = feed.logs_on("run-1", &host);
        assert_eq!(next.len(), 2);
        assert_eq!(next[0]["record"]["message"], "rewound line");
        assert_eq!(next[1]["record"]["message"], "after rewind");

        let commands = host.commands.lock();
        assert_eq!(commands[0], ["zeroshot", "logs", "run-1"]);
        assert_eq!(
            commands[1],
            ["zeroshot", "logs", "run-1", "--after", "c:10"]
        );
        assert_eq!(commands[2], ["zeroshot", "logs", "run-1"]);
        assert_eq!(commands[3], ["zeroshot", "logs", "run-1", "--after", "c:2"]);
    }
}
