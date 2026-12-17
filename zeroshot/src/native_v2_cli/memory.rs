use std::path::PathBuf;

use serde_json::Value;

use super::NativeV2CliError;
use crate::active_memory::postmortem::initialize;

/// Inspect Active Memory or initialize it with the dedicated skill.
#[derive(Clone, Debug, Eq, PartialEq, clap::Subcommand)]
pub enum MemoryCommand {
    /// Export active lessons as one JSON snapshot. Defaults to JSON.
    List {
        /// Print JSON (also the default).
        #[arg(long)]
        json: bool,
        /// Named direct or hosted target; omitted selects local memory.
        #[arg(long, value_name = "NAME")]
        target: Option<String>,
        /// GitHub owner/name; ambiguous identities require --repository-id.
        #[arg(long, value_name = "OWNER/REPO", conflicts_with = "repository_id")]
        repository: Option<String>,
        /// Exact opaque repository identity.
        #[arg(long, value_name = "ID")]
        repository_id: Option<String>,
        /// Limit to repository or graph lessons; omitted selects both.
        #[arg(long, value_parser = ["repository", "graph"])]
        scope: Option<String>,
        /// Lowercase SHA-256 of the compiled graph; implies graph scope.
        #[arg(long, value_name = "HASH")]
        graph_hash: Option<String>,
    },
    /// Initialize local Active Memory or resume its saved work.
    ///
    /// Creates a private session directory on the first call. Later calls return pending agent
    /// tasks, validate their responses, and publish after complete maintenance. The
    /// zeroshot-memory-init skill orchestrates the specialists using the host's connections.
    /// This command makes no model calls. It discovers all finished local runs and uses their
    /// recorded checkouts for current-source maintenance.
    Init {
        /// Repositories to exclude by inventory alias: name, owner/repo, absolute path or repo ID.
        /// Comma-separated or repeated; saved with the session. Matching is exact and case-sensitive.
        #[arg(long, value_name = "REPO", value_delimiter = ',', num_args = 1..)]
        ignore_repos: Vec<String>,
        /// Graphs to exclude by exact authored root name or graph hash shown in the inventory.
        /// Comma-separated or repeated; saved with the session. Matching is exact and case-sensitive.
        #[arg(long, value_name = "GRAPH", value_delimiter = ',', num_args = 1..)]
        ignore_graphs: Vec<String>,
        /// Private session directory outside repository checkouts; created if it does not exist.
        #[arg(long, value_name = "DIR")]
        directory: PathBuf,
    },
}

pub(super) async fn execute(command: &MemoryCommand) -> Result<Value, NativeV2CliError> {
    if let MemoryCommand::List { .. } = command {
        let request = command.export_request()?;
        let path = super::support::default_local_state_root()?
            .join("active-memory")
            .join("lessons.sqlite3");
        let result = tokio::task::spawn_blocking(move || {
            crate::active_memory::export_memory(&path, &request)
        })
        .await
        .map_err(|_| NativeV2CliError::Local("memory export task failed".into()))?
        .map_err(|error| NativeV2CliError::Local(error.to_string()))?;
        return serde_json::to_value(result).map_err(Into::into);
    }
    let MemoryCommand::Init {
        ignore_repos,
        ignore_graphs,
        directory,
    } = command
    else {
        unreachable!()
    };
    let filters = initialize::Ignore::new(ignore_repos, ignore_graphs)
        .map_err(|error| NativeV2CliError::Local(error.to_string()))?;
    initialize::init(
        super::support::default_local_state_root()?,
        directory,
        filters,
    )
    .await
    .map_err(|error| NativeV2CliError::Local(error.to_string()))
}

impl MemoryCommand {
    pub fn is_local(&self) -> bool {
        !matches!(
            self,
            Self::List {
                target: Some(_),
                ..
            }
        )
    }

    pub(crate) fn export_request(
        &self,
    ) -> Result<openengine_cluster_protocol::MemoryExportRequest, NativeV2CliError> {
        let Self::List {
            repository,
            repository_id,
            scope,
            graph_hash,
            ..
        } = self
        else {
            return Err(NativeV2CliError::ProcessCommand);
        };
        let request = openengine_cluster_protocol::MemoryExportRequest {
            repository: repository.clone(),
            repository_id: repository_id.clone(),
            graph_hash: graph_hash.clone(),
            scope: match scope.as_deref() {
                Some("repository") => {
                    Some(openengine_cluster_protocol::MemoryExportScope::Repository)
                }
                Some("graph") => Some(openengine_cluster_protocol::MemoryExportScope::Graph),
                None => None,
                _ => return Err(NativeV2CliError::Usage("invalid memory scope".into())),
            },
        };
        request
            .validate()
            .map_err(|error| NativeV2CliError::Usage(error.into()))?;
        Ok(request)
    }
}
