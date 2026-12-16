//! Read-only run data supplied by the embedding application or the standalone CLI.
use crate::host::{Host, default_host, run_strings};
use serde_json::Value;

use super::{Listing, RunTarget, run_discovery, zeroshot_logs};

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
}

impl CliRunFeed {
    pub fn new(target: RunTarget) -> Self {
        Self { target }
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
        HostRunFeed(&self.target.on(default_host())).logs(id)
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
