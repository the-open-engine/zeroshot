//! Host composition for local and direct-target Active Memory.
//!
//! A host chooses the persistent namespace. Workers receive only scoped cards from a
//! frozen run snapshot, never the database path or mutation authority.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use openengine_cluster_protocol::RunId;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::active_memory::{
    ActiveMemoryError, ActiveMemoryStore, LessonVersion, MemoryIndex, MemorySnapshot,
    RetrievalQuery, RetrievalResult, ScopeQuery, SuppliedMemoryManifest, ToolObservation,
};
use crate::active_memory::hooks::{ActiveMemoryHooks, ActiveMemorySource, HookQuery};
use crate::active_memory::postmortem::{
    BuiltinPostmortem, BuiltinPostmortemConfig, PostmortemError, PostmortemReport,
    PostmortemRequest, RunPostmortem, SuppliedLessonSource,
};
use crate::native_v2_contract::AdmittedRun;
use crate::native_v2_runner::{
    AuxiliaryRunnerFactory, NativeNodeRunner, NodeHandle, NodeRunRequest, NodeRunner,
    NodeRunnerError,
};

const MAX_QUERY_BYTES: usize = 65_536;
const MAX_QUERY_FIELDS: usize = 1024;
const MAX_SESSIONS: usize = 16_384;
const MAX_TOOL_OBSERVATIONS: usize = 512;

pub struct MemoryPreparation<'a> {
    pub admitted: &'a AdmittedRun,
    pub workspace: &'a Path,
    pub storage: Option<&'a Path>,
}

/// Prepared before adapters are built, so every lane shares one immutable index.
pub struct PreparedActiveMemory {
    pub hooks: Arc<ActiveMemoryHooks>,
    store: Arc<dyn crate::active_memory::ActiveMemoryBackend>,
    snapshot: MemorySnapshot,
    source: Arc<RunMemorySource>,
    repository: Option<String>,
    graph_hash: String,
}

impl PreparedActiveMemory {
    pub fn prepare(request: MemoryPreparation<'_>) -> Result<Option<Self>, ActiveMemoryError> {
        let config = request.admitted.runtime.active_memory();
        let Some(storage) = enabled_storage(&request) else {
            return Ok(None);
        };
        config
            .validate()
            .map_err(|_| ActiveMemoryError::Invalid("context token limits".into()))?;
        // Bootstrap/config paths are host-owned. Still reject accidental placement in the checkout.
        crate::native_v2_local::validate_workspace_state(request.workspace, storage)
            .map_err(|_| ActiveMemoryError::UnsafeStorage)?;
        let repository = request
            .admitted
            .workspace
            .is_none()
            .then(|| repository_key(request.admitted, request.workspace));
        let graph_hash = authored_graph_hash(request.admitted)?;
        let store = ActiveMemoryStore::open(storage)?;
        let snapshot = store.snapshot(&ScopeQuery {
            repository: repository.clone(),
            graph_hash: Some(graph_hash.clone()),
            node_id: None,
            repository_lessons: config.repository && repository.is_some(),
            graph_lessons: config.graph,
        })?;
        Self::from_snapshot(
            request,
            crate::active_memory::SqliteMemoryBackend::shared(Arc::new(tokio::sync::Mutex::new(
                store,
            ))),
            snapshot,
            (repository, graph_hash),
        )
        .map(Some)
    }

    pub async fn prepare_hosted(
        request: MemoryPreparation<'_>,
        backend: Option<Arc<dyn crate::active_memory::ActiveMemoryBackend>>,
        run: &RunId,
    ) -> Result<Option<Self>, ActiveMemoryError> {
        let Some(backend) = backend else {
            return Self::prepare(request);
        };
        let config = request.admitted.runtime.active_memory();
        if !config.enabled() {
            return Ok(None);
        }
        config
            .validate()
            .map_err(|_| ActiveMemoryError::Invalid("context token limits".into()))?;
        let repository = request
            .admitted
            .workspace
            .is_none()
            .then(|| repository_key(request.admitted, request.workspace));
        let graph_hash = authored_graph_hash(request.admitted)?;
        let scope = ScopeQuery {
            repository: repository.clone(),
            graph_hash: Some(graph_hash.clone()),
            node_id: None,
            repository_lessons: config.repository && repository.is_some(),
            graph_lessons: config.graph,
        };
        let snapshot = backend.snapshot(run, &scope).await?;
        if snapshot
            .lessons
            .iter()
            .any(|lesson| !lesson.scope.matches(&scope))
        {
            return Err(ActiveMemoryError::Invalid(
                "host memory scope mismatch".into(),
            ));
        }
        Self::from_snapshot(request, backend, snapshot, (repository, graph_hash)).map(Some)
    }

    fn from_snapshot(
        request: MemoryPreparation<'_>,
        store: Arc<dyn crate::active_memory::ActiveMemoryBackend>,
        snapshot: MemorySnapshot,
        identity: (Option<String>, String),
    ) -> Result<Self, ActiveMemoryError> {
        let (repository, graph_hash) = identity;
        let config = request.admitted.runtime.active_memory();
        let source = Arc::new(RunMemorySource {
            index: MemoryIndex::new(snapshot.clone())?,
            workspace: request.workspace.to_path_buf(),
            node_budget: config.node_injection_tokens as usize
                * crate::active_memory::ESTIMATED_BYTES_PER_TOKEN,
            hook_budget: config.hook_injection_tokens as usize
                * crate::active_memory::ESTIMATED_BYTES_PER_TOKEN,
            repository_enabled: config.repository && repository.is_some(),
            graph_enabled: config.graph,
            nodes: request
                .admitted
                .runtime
                .nodes()
                .keys()
                .map(|node| node.as_str().to_owned())
                .collect(),
            state: Mutex::new(ExposureState::default()),
        });
        let hooks = Arc::new(ActiveMemoryHooks::new(source.clone())?);
        Ok(Self {
            hooks,
            store,
            snapshot,
            source,
            repository,
            graph_hash,
        })
    }

    /// The global agents reuse the same admitted provider adapters with isolated sessions.
    pub fn wrap(self, admitted: &AdmittedRun, runner: NativeNodeRunner) -> Arc<dyn NodeRunner> {
        let factory = runner.auxiliary_factory();
        let postmortem: Option<Arc<dyn RunPostmortem>> =
            if admitted.runtime.global_agents().postmortem.enabled {
                Some(Arc::new(BuiltinPostmortem::new(BuiltinPostmortemConfig {
                    store: self.store,
                    factory: factory.clone(),
                    snapshot: self.snapshot,
                    supplied: self.source.clone(),
                    repository: self.repository,
                    graph_hash: self.graph_hash,
                    workspace: self.source.workspace.clone(),
                })))
            } else {
                None
            };
        Arc::new(MemoryNodeRunner {
            inner: Arc::new(runner),
            postmortem,
            factory: Some(factory),
            _hooks: Some(self.hooks),
        })
    }
}

fn enabled_storage<'a>(request: &MemoryPreparation<'a>) -> Option<&'a Path> {
    request.storage.filter(|_| {
        request.admitted.runtime.active_memory().enabled()
            && request.admitted.runtime.nodes().values().any(|binding| {
                matches!(
                    binding,
                    crate::native_v2_contract::NodeRuntimeBinding::Agent { .. }
                )
            })
    })
}

struct MemoryNodeRunner {
    inner: Arc<dyn NodeRunner>,
    postmortem: Option<Arc<dyn RunPostmortem>>,
    factory: Option<Arc<dyn AuxiliaryRunnerFactory>>,
    _hooks: Option<Arc<ActiveMemoryHooks>>,
}

/// Keeps global work at the host while the main runner uses the capsule transport.
pub fn attach_postmortem(
    inner: Arc<dyn NodeRunner>,
    postmortem: Option<Arc<dyn RunPostmortem>>,
) -> Arc<dyn NodeRunner> {
    Arc::new(MemoryNodeRunner {
        inner,
        postmortem,
        factory: None,
        _hooks: None,
    })
}

pub fn unavailable_memory(inner: Arc<dyn NodeRunner>, reason: String) -> Arc<dyn NodeRunner> {
    attach_postmortem(inner, Some(Arc::new(UnavailableMemory(reason))))
}

pub(crate) fn initialization_diagnostic(path: Option<&Path>, error: &ActiveMemoryError) -> String {
    use std::error::Error;
    let location = path.map_or_else(String::new, |path| format!(" for {}", path.display()));
    let mut message = format!("Active Memory recall and postmortem unavailable{location}: {error}");
    if let ActiveMemoryError::Encoding(cause) = error {
        // Parser messages can quote private stored values, including unrecognized scope tags.
        message.push_str(&format!(
            ": {:?} JSON error at line {} column {}",
            cause.classify(),
            cause.line(),
            cause.column(),
        ));
    } else {
        let mut source = error.source();
        while let Some(cause) = source {
            message.push_str(&format!(": {cause}"));
            source = cause.source();
        }
    }
    crate::native_v2_runner::bounded_log_text(message, crate::v2_run_ledger::MAX_SAFE_LOG_BYTES)
}

struct UnavailableMemory(String);

#[async_trait]
impl RunPostmortem for UnavailableMemory {
    fn initialization_error(&self) -> Option<&str> {
        Some(&self.0)
    }

    async fn run(
        &self,
        _request: PostmortemRequest,
        _cancellation: tokio::sync::watch::Receiver<bool>,
    ) -> Result<PostmortemReport, PostmortemError> {
        Err(PostmortemError::Detail(self.0.clone()))
    }
}

#[async_trait]
impl NodeRunner for MemoryNodeRunner {
    fn replace_file_inputs(&self, roots: Vec<std::path::PathBuf>) {
        self.inner.replace_file_inputs(roots);
    }

    fn file_inputs(&self) -> Vec<std::path::PathBuf> {
        self.inner.file_inputs()
    }

    fn delivery_hooks(&self) -> Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>> {
        self.inner.delivery_hooks()
    }

    async fn capture_conversations(
        &self,
        run_id: &RunId,
    ) -> crate::native_v2_runner::conversations::ConversationCapture {
        self.inner.capture_conversations(run_id).await
    }
    async fn restore_conversations(
        &self,
        history: &[crate::full_v1_reducer::DurableExecution],
        files: Option<crate::native_v2_runner::conversations::ConversationFiles>,
    ) {
        self.inner.restore_conversations(history, files).await;
    }

    fn postmortem(&self) -> Option<Arc<dyn RunPostmortem>> {
        self.postmortem.clone()
    }
    async fn start(&self, request: NodeRunRequest) -> Result<NodeHandle, NodeRunnerError> {
        self.inner.start(request).await
    }
    async fn close_run(&self, run_id: &RunId) {
        let close_global = async {
            if let Some(factory) = &self.factory {
                factory.close_run(run_id).await;
            }
        };
        tokio::join!(self.inner.close_run(run_id), close_global);
    }
}

#[derive(Default)]
struct ExposureState {
    sessions: BTreeMap<String, BTreeSet<LessonVersion>>,
    /// Tool-call lessons given to a conversation whose harness does not keep them, with the
    /// execution that received them. A later execution starts over, because that conversation
    /// no longer holds them.
    unkept: BTreeMap<String, (u64, BTreeSet<LessonVersion>)>,
    supplied: BTreeSet<LessonVersion>,
    deliveries: BTreeMap<LessonVersion, super::LessonDelivery>,
    unavailable: bool,
    observation_seq: u64,
    observations: VecDeque<ToolObservation>,
}

/// Matching takes one short in-memory lock; no filesystem or model work occurs on this path.
struct RunMemorySource {
    index: MemoryIndex,
    workspace: PathBuf,
    node_budget: usize,
    hook_budget: usize,
    repository_enabled: bool,
    graph_enabled: bool,
    nodes: BTreeSet<String>,
    state: Mutex<ExposureState>,
}

impl RunMemorySource {
    fn observe_tool(&self, query: &HookQuery, retrieval: &RetrievalQuery) -> Option<u64> {
        let Ok(mut state) = self.state.lock() else {
            return None;
        };
        let Some(seq) = state.observation_seq.checked_add(1) else {
            state.unavailable = true;
            return None;
        };
        state.observation_seq = seq;
        if state.observations.len() == MAX_TOOL_OBSERVATIONS {
            // Preserve the beginning and end of a long run, with a fixed memory bound.
            state.observations.remove(MAX_TOOL_OBSERVATIONS / 2);
        }
        state.observations.push_back(ToolObservation {
            seq,
            node_id: query.node_id.clone(),
            execution_id: query.execution_id,
            timestamp_ms: crate::native_v2_runner::current_timestamp().get(),
            tool_name: crate::native_v2_runner::bounded_log_text(query.tool_name.clone(), 96),
            paths: observed_paths(retrieval),
        });
        Some(seq)
    }

    /// `unkept` names the execution of a tool call whose harness does not keep what it is given.
    fn select(
        &self,
        (session, node_id, execution_id, tool_seq): (&str, &str, Option<u64>, Option<u64>),
        (budget, unkept): (usize, Option<u64>),
        select: impl FnOnce(usize, &BTreeSet<LessonVersion>) -> RetrievalResult,
    ) -> String {
        let Ok(mut state) = self.state.lock() else {
            return String::new();
        };
        let state = &mut *state;
        let known = match unkept {
            Some(_) => state.unkept.contains_key(session),
            None => state.sessions.contains_key(session),
        };
        if !known && state.sessions.len().max(state.unkept.len()) >= MAX_SESSIONS {
            state.unavailable = true;
            return String::new();
        }
        let delivered = match unkept {
            Some(execution) => {
                let entry = state.unkept.entry(session.to_owned()).or_default();
                if entry.0 != execution {
                    *entry = (execution, BTreeSet::new());
                }
                &mut entry.1
            }
            None => state.sessions.entry(session.to_owned()).or_default(),
        };
        let result = select(budget, delivered);
        let versions: Vec<_> = result
            .cards
            .iter()
            .map(|card| card.version.clone())
            .collect();
        delivered.extend(versions.iter().cloned());
        for card in result.cards {
            state
                .deliveries
                .entry(card.version.clone())
                .or_insert(super::LessonDelivery {
                    lesson: card.version,
                    node_id: node_id.to_owned(),
                    execution_id,
                    tool_seq,
                    trigger: card.trigger,
                });
        }
        state.supplied.extend(versions);
        result.context
    }
}

impl ActiveMemorySource for RunMemorySource {
    fn tool_context(&self, query: &HookQuery) -> String {
        if !self.nodes.contains(&query.node_id) {
            return String::new();
        }
        let mut retrieval = RetrievalQuery {
            workspace: self.workspace.clone(),
            tool_cwd: Some(query.cwd.clone()),
            ..Default::default()
        };
        let input = decoded_input(&query.tool_input);
        // Keep the primary shell command at the beginning for lexical `cd` resolution.
        if let Some(command) = input
            .get("cmd")
            .or_else(|| input.get("command"))
            .and_then(Value::as_str)
        {
            append_bounded(&mut retrieval.text, command);
        }
        let mut fields = 0;
        collect_tool_input(&input, &mut retrieval, &mut fields, 0);
        append_bounded(&mut retrieval.text, &query.tool_name);
        let tool_seq = self.observe_tool(query, &retrieval);
        if !self.repository_enabled {
            return String::new();
        }
        let unkept = (!query.context_kept).then_some(query.execution_id);
        self.select(
            (
                &query.session_key,
                &query.node_id,
                Some(query.execution_id),
                tool_seq,
            ),
            (self.hook_budget, unkept),
            |budget, delivered| self.index.retrieve(&retrieval, budget, delivered),
        )
    }

    fn graph_context(&self, node_id: &str, session_key: &str) -> String {
        if !self.graph_enabled || !self.nodes.contains(node_id) {
            return String::new();
        }
        self.select(
            (session_key, node_id, None, None),
            (self.node_budget, None),
            |budget, delivered| self.index.graph_guidance(node_id, budget, delivered),
        )
    }

    fn unavailable(&self, _reason: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.unavailable = true;
        }
    }
}

fn decoded_input(input: &Value) -> Cow<'_, Value> {
    if let Some(text) = input.as_str().filter(|text| text.len() <= MAX_QUERY_BYTES) {
        if let Ok(decoded) = serde_json::from_str::<Value>(text) {
            return Cow::Owned(decoded);
        }
    }
    Cow::Borrowed(input)
}

impl SuppliedLessonSource for RunMemorySource {
    fn deliveries(&self) -> Vec<super::LessonDelivery> {
        self.state
            .lock()
            .map(|state| state.deliveries.values().cloned().collect())
            .unwrap_or_default()
    }
    fn tool_observations(&self) -> Vec<ToolObservation> {
        self.state
            .lock()
            .map(|state| state.observations.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn manifest(&self) -> Option<SuppliedMemoryManifest> {
        let state = self.state.lock().ok()?;
        // A broken delivery path cannot prove the complete supplied set. Maintenance abstains.
        if state.unavailable {
            return None;
        }
        Some(SuppliedMemoryManifest {
            lessons: state.supplied.iter().cloned().collect(),
        })
    }
}

fn observed_paths(query: &RetrievalQuery) -> Vec<String> {
    let cwd = query.tool_cwd.as_deref().unwrap_or(&query.workspace);
    query
        .paths
        .iter()
        .filter_map(|path| crate::active_memory::normalize_path(&query.workspace, cwd, path))
        .filter(|path| path.len() <= 256)
        .take(4)
        .collect()
}

fn collect_tool_input(value: &Value, query: &mut RetrievalQuery, fields: &mut usize, depth: usize) {
    if *fields >= MAX_QUERY_FIELDS || depth > 8 || query.text.len() >= MAX_QUERY_BYTES {
        return;
    }
    *fields += 1;
    match value {
        Value::String(text) => append_bounded(&mut query.text, text),
        Value::Array(values) => {
            collect_array_fields(values, query, fields, depth);
        }
        Value::Object(values) => {
            collect_object_fields(values, query, fields, depth);
        }
        _ => {}
    }
}

fn collect_array_fields(
    values: &[Value],
    query: &mut RetrievalQuery,
    fields: &mut usize,
    depth: usize,
) {
    for value in values.iter().take(MAX_QUERY_FIELDS - *fields) {
        collect_tool_input(value, query, fields, depth + 1);
    }
}

fn collect_object_fields(
    values: &serde_json::Map<String, Value>,
    query: &mut RetrievalQuery,
    fields: &mut usize,
    depth: usize,
) {
    for (key, value) in values.iter().take(MAX_QUERY_FIELDS - *fields) {
        collect_tool_field(key, value, query);
        if !is_primary_command(key, value, depth) {
            collect_tool_input(value, query, fields, depth + 1);
        }
    }
}

fn is_primary_command(key: &str, value: &Value, depth: usize) -> bool {
    depth == 0 && matches!(key, "cmd" | "command") && value.is_string()
}

fn collect_tool_field(key: &str, value: &Value, query: &mut RetrievalQuery) {
    let Some(path) = value.as_str().filter(|path| path.len() <= 2048) else {
        return;
    };
    if is_file_field(key) && query.paths.len() < 128 {
        query.paths.push(path.to_owned());
    }
    if matches!(key, "workdir" | "cwd" | "workingDirectory") {
        let path = Path::new(path);
        query.tool_cwd = Some(if path.is_absolute() {
            path.to_path_buf()
        } else {
            query
                .tool_cwd
                .as_deref()
                .unwrap_or(&query.workspace)
                .join(path)
        });
    }
}

fn is_file_field(key: &str) -> bool {
    matches!(key, "file_path" | "filePath" | "path" | "file" | "filename")
}

fn append_bounded(output: &mut String, text: &str) {
    if output.len() >= MAX_QUERY_BYTES {
        return;
    }
    output.push(' ');
    let mut end = text.len().min(MAX_QUERY_BYTES - output.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    output.push_str(&text[..end]);
}

/// Stable admitted source identity crosses local and Docker placement without storing locators.
pub fn repository_key(admitted: &AdmittedRun, workspace: &Path) -> String {
    repository_key_for_source(admitted.source.as_ref(), workspace)
}

pub(crate) fn repository_key_for_source(
    source: Option<&openengine_cluster_protocol::ResolvedSource>,
    workspace: &Path,
) -> String {
    let identity = match source {
        Some(source) => match source.remote.as_ref() {
            Some(remote) => remote_identity(&remote.url),
            None => return repository_key_for_repository(&source.repository),
        },
        None => format!("local:{}", workspace.to_string_lossy()),
    };
    identity_key(&identity)
}

pub(super) fn repository_key_for_repository(
    repository: &openengine_cluster_protocol::SourceRepositoryId,
) -> String {
    identity_key(&format!("source:{}", repository.as_str()))
}

pub(super) fn repository_key_for_remote(
    remote: &openengine_cluster_protocol::GitRemoteUrl,
) -> String {
    identity_key(&remote_identity(remote))
}

/// Both native GitHub identity namespaces for one verified name, without run-history access.
pub fn github_repository_keys(name: &str) -> Result<[String; 2], ActiveMemoryError> {
    if !openengine_cluster_protocol::valid_memory_repository_name(name) {
        return Err(ActiveMemoryError::Invalid(
            "repository must be a GitHub owner/name".into(),
        ));
    }
    let remote =
        openengine_cluster_protocol::GitRemoteUrl::new(format!("https://github.com/{name}.git"))
            .map_err(|_| ActiveMemoryError::Invalid("invalid GitHub repository".into()))?;
    let repository = openengine_cluster_protocol::SourceRepositoryId::new(name)
        .map_err(|_| ActiveMemoryError::Invalid("invalid GitHub repository".into()))?;
    Ok([
        repository_key_for_remote(&remote),
        repository_key_for_repository(&repository),
    ])
}

fn identity_key(identity: &str) -> String {
    format!("repo:{:x}", Sha256::digest(identity.as_bytes()))
}

fn remote_identity(remote: &openengine_cluster_protocol::GitRemoteUrl) -> String {
    // Derive from the checkout locator through the existing provider registry. Caller-authored
    // forge metadata is not evidence of which repository was actually checked out.
    match crate::source_code_provider::adapters::core::forge_identity(remote) {
        Ok(Some(forge)) => format!(
            "forge:{}/{}",
            forge.provider.as_str(),
            forge.repository.as_str()
        ),
        _ => format!("remote:{}", remote.as_str()),
    }
}

pub fn authored_graph_hash(admitted: &AdmittedRun) -> Result<String, ActiveMemoryError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&admitted.graph)?)
    ))
}

#[cfg(test)]
mod tests;
