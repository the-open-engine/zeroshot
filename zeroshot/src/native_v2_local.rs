//! Trusted local-host composition for one native-v2 run in a selected folder.
//!
//! Repository metadata is optional until the graph asks for Git delivery. Provider values are
//! selected only for admitted requirements. The candidate runs as the invoking user; the folder
//! and its mutations remain user-owned.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use openengine_cluster_protocol::{
    GitTransportCredentials, RunId, RunSubmission, RuntimeLane, RuntimePlan, ResolvedSource,
};
use thiserror::Error;

use crate::native_v2_candidate::{
    NativeV2CandidateConfig, NativeV2CandidateCommentDelivery, NativeV2CandidateDelivery,
    NativeV2CandidateError, NativeV2HarnessConfig, TrustedDeliveryCapabilities,
    build_local_native_v2_candidate_with_authority, build_local_owner_native_v2_candidate,
};
use crate::native_v2_cli::PreparedRunRequest;
use crate::native_v2_contract::AdmittedRun;
use crate::native_v2_capsule::provider_process::LocalHarnessEnvironment;
use crate::native_v2_delivery::{NativeV2DeliveryConfig, TrustedGitHubTokenFile};
use crate::native_v2_delivery::validation::TrustedDeliveryValidator;
mod token_file;
pub(crate) use token_file::{take_github_authority, take_delivery_validator};
use crate::source_code_provider::adapters::core::SourceDeliveryFactoryRequest;
use crate::native_v2_runner::{NativeNodeRunner, NodeRunner};
use crate::native_v2_supervisor::{RunEnvironment, RunEnvironmentError};

#[cfg(not(windows))]
const DEFAULT_SEARCH_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
const PI_BIN_ENV: &str = "ZEROSHOT_PI_BIN";
const MAX_GIT_OUTPUT_BYTES: usize = 16 * 1024;

mod forge;
mod registered;
pub(crate) use registered::{registered_providers, validate_registered_logins};
mod source;
pub(crate) use forge::{check_forge_access, check_restored_forge_access};
use source::resolved_git_source;
pub(crate) use source::validate_remote_base_branch;
pub(crate) use source::verified_detached_branch;
mod workspace;
pub(crate) use workspace::{validate_workspace_state, create_run_worktree, prepare_branch_source};
pub(crate) use workspace::resolve_workspace;

#[derive(Debug, Error)]
pub enum LocalCompositionError {
    #[error(transparent)]
    ProcessEnvironment(#[from] crate::native_v2_capsule::ProcessEnvironmentError),
    #[error("current working folder could not be resolved")]
    Workspace,
    #[error(
        "workspace {workspace:?} overlaps state {state:?}; choose another folder or external ZEROSHOT_STATE_DIR"
    )]
    WorkspaceStateOverlap { workspace: PathBuf, state: PathBuf },
    #[error(
        "HEAD is detached; return to branch `{branch}` with `git switch {branch}` before starting Git delivery"
    )]
    DetachedHead { branch: String },
    #[error(
        "HEAD is detached; switch to the run's branch with `git switch BRANCH` before starting Git delivery; its branch could not be verified from retained recovery metadata or checkout history"
    )]
    DetachedHeadUnknown,
    #[error(
        "local review delivery cannot start on its target branch `{branch}`; start from a feature branch, or use --worktree"
    )]
    DeliveryOnTarget { branch: String },
    #[error(
        "--worktree-base remote requires an upstream; configure one with `git branch --set-upstream-to=REMOTE/BRANCH`, or choose --worktree-base local"
    )]
    MissingWorktreeUpstream,
    #[error("could not prepare the retained Git worktree: {0}")]
    Worktree(String),
    #[error("Git delivery needs a credential-free HTTPS or SSH remote")]
    RepositoryIdentity,
    #[error("multiple eligible Git remotes were found; configure a branch upstream")]
    AmbiguousRemote,
    #[error("Git delivery requires a committed repository source")]
    DeliverySourceRequired,
    #[error(
        "remote does not have target branch `{branch}`; set the intended upstream (for example `git branch --set-upstream-to=origin/main`) or create the worktree from `origin/main`"
    )]
    MissingRemoteBase { branch: String },
    #[error(
        "could not verify target branch `{branch}` on the remote; check remote connectivity and credentials"
    )]
    RemoteBaseCheck { branch: String },
    #[error("Git delivery credentials are invalid")]
    DeliveryCredentials,
    #[error("{0}")]
    ForgeAccess(String),
    #[error("current Git resolved source is invalid")]
    ResolvedSource,
    #[error("local run identity could not be assigned")]
    RunIdentity,
    #[error("context repositories require a Docker target")]
    ContextRequiresTarget,
    #[error("local environment scripts require Linux or macOS with Bash")]
    EnvironmentScriptsUnavailable,
    #[error(transparent)]
    SourceDelivery(#[from] crate::native_v2_admission::NativeV2AdmissionError),
    #[error(transparent)]
    RunEnvironment(#[from] RunEnvironmentError),
    #[error("local controller storage could not be prepared")]
    Storage,
    #[error("trusted local delivery validator configuration is invalid")]
    DeliveryValidator,
    #[error("trusted local GitHub credential configuration is invalid")]
    GitHubTokenFile,
    #[error("local harness environment could not be represented")]
    NativeEnvironment,
    #[error("ZEROSHOT_PI_BIN must be an absolute path to an executable file")]
    InvalidPiExecutable,
    #[error("lane {lane} needs the `{executable}` executable on PATH")]
    MissingLaneExecutable {
        lane: RuntimeLane,
        executable: &'static str,
    },
    #[error("{0}")]
    UnsupportedLaneVersion(String),
    #[error("Git delivery needs the `{executable}` executable on PATH")]
    MissingDeliveryExecutable { executable: &'static str },
    #[error(
        "Git delivery requires a clean checkout; commit, stash or remove these changes before starting the run:\n{0}"
    )]
    DirtyCheckout(Box<crate::source_code_provider::GitCommandFailure>),
    #[error("could not inspect the Git checkout before delivery: {0}")]
    CheckoutInspection(String),
    #[error(transparent)]
    Harness(#[from] crate::harnesses::HarnessError),
    #[error(transparent)]
    Candidate(#[from] NativeV2CandidateError),
}

/// Host-assigned immutable inputs for one local controller process.
pub struct PreparedLocalRun {
    pub original_input: Option<serde_json::Value>,
    pub run_id: RunId,
    pub delivery_run_id: RunId,
    pub submission: RunSubmission,
    pub environment: RunEnvironment,
    pub github_token: Option<String>,
    pub github_token_file: Option<TrustedGitHubTokenFile>,
    pub delivery_validator: Option<TrustedDeliveryValidator>,
    pub git_credentials: Option<GitTransportCredentials>,
    pub workspace: PathBuf,
    pub local_branch: Option<String>,
    pub invoking_workspace: Option<PathBuf>,
    pub request_digest: Option<openengine_cluster_protocol::Sha256Digest>,
    pub workspace_revision: Option<openengine_cluster_protocol::SourceRevisionId>,
    pub native_environment: BTreeMap<String, String>,
}

pub struct LocalProcessCandidateRequest<'a> {
    pub delivery_receipt: Option<serde_json::Value>,
    pub admitted: &'a AdmittedRun,
    pub delivery_run_id: RunId,
    pub adopt_existing_delivery: bool,
    pub workspace: &'a Path,
    pub local_branch: Option<String>,
    pub storage: &'a Path,
    pub memory_storage: Option<&'a Path>,
    pub github_token: Option<String>,
    pub github_token_file: Option<TrustedGitHubTokenFile>,
    pub delivery_validator: Option<TrustedDeliveryValidator>,
    pub git_credentials: Option<GitTransportCredentials>,
    pub native_environment: &'a BTreeMap<String, String>,
}

pub(crate) async fn validate_clean_checkout(
    prepared: &PreparedLocalRun,
    git_program: &Path,
) -> Result<(), LocalCompositionError> {
    if crate::native_v2_admission::delivery_capabilities(&prepared.submission.graph.root).is_empty()
    {
        return Ok(());
    }
    let changed = crate::native_v2_delivery::git::SystemGit::new(git_program.to_owned())
        .with_local_environment(Some(prepared.native_environment.clone()))
        .uncommitted_changes(&prepared.workspace)
        .await
        .map_err(|error| LocalCompositionError::CheckoutInspection(error.to_string()))?;
    match changed {
        Some(diagnostic) => Err(LocalCompositionError::DirtyCheckout(Box::new(diagnostic))),
        None => Ok(()),
    }
}

/// Snapshots local source and revalidates the request's exact runtime environment.
pub fn prepare_local_run(
    request: PreparedRunRequest,
    current_directory: &Path,
    git_program: &Path,
) -> Result<PreparedLocalRun, LocalCompositionError> {
    validate_local_environment(request.intent.environment.as_ref())?;
    let (workspace, source) = prepare_local_source(&request, current_directory, git_program)?;
    let mut submission = local_submission(&request.intent, source);
    if let Some(config) = &mut submission.workspace {
        config.local_directory = Some(
            workspace
                .to_str()
                .ok_or(LocalCompositionError::Workspace)?
                .into(),
        );
    }
    let environment = RunEnvironment::exact_for_submission(&submission, request.connections)?;
    let mut native_environment = capture_local_native_environment(current_directory)?;
    let (github_token, github_token_file) = take_github_authority(
        &mut native_environment,
        request.github_token,
        current_directory,
        &workspace,
    )?;
    let delivery_validator = take_delivery_validator(&mut native_environment, &workspace)?;
    Ok(PreparedLocalRun {
        original_input: None,
        local_branch: if request.worktree.is_some()
            || !crate::native_v2_admission::delivery_capabilities(&submission.graph.root).is_empty()
        {
            source::attached_branch(&workspace, git_program).ok()
        } else {
            None
        },
        invoking_workspace: None,
        request_digest: None,
        workspace_revision: None,
        delivery_run_id: request.run_id.clone(),
        run_id: request.run_id,
        submission,
        environment,
        github_token,
        github_token_file,
        delivery_validator,
        git_credentials: request.git_credentials,
        workspace,
        native_environment,
    })
}

pub(crate) fn selected_local_directory(
    request: &PreparedRunRequest,
    invoking_directory: &Path,
) -> PathBuf {
    let selected = request
        .cwd
        .as_deref()
        .or_else(|| {
            request
                .intent
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.local_directory.as_deref())
                .map(Path::new)
        })
        .unwrap_or(invoking_directory);
    if selected.is_absolute() {
        selected.to_owned()
    } else {
        invoking_directory.join(selected)
    }
}

pub(crate) fn prepare_local_source(
    request: &PreparedRunRequest,
    invoking_directory: &Path,
    git_program: &Path,
) -> Result<(PathBuf, Option<ResolvedSource>), LocalCompositionError> {
    let selected = selected_local_directory(request, invoking_directory);
    if request.intent.workspace.is_some() {
        let workspace =
            std::fs::canonicalize(&selected).map_err(|_| LocalCompositionError::Workspace)?;
        if !workspace.is_dir() {
            return Err(LocalCompositionError::Workspace);
        }
        return Ok((workspace, None));
    }
    let workspace = resolve_workspace(&selected, git_program)?;
    let required =
        !crate::native_v2_admission::delivery_capabilities(&request.intent.graph.root).is_empty();
    let source = match &request.source {
        Some(source) => Some(source.resolved.clone()),
        None if required => Some(resolved_git_source(
            &workspace,
            git_program,
            request.source_connection.clone(),
        )?),
        None => resolved_git_source(&workspace, git_program, None).ok(),
    };
    crate::native_v2_admission::validate_source_delivery(source.as_ref(), &request.intent.graph)
        .map_err(LocalCompositionError::from)?;
    Ok((workspace, source))
}

pub(crate) fn local_submission(
    intent: &crate::native_v2_cli::TargetRunIntent,
    source: Option<ResolvedSource>,
) -> RunSubmission {
    RunSubmission {
        profile_name: intent.profile_name.clone(),
        environment_name: intent.environment_name.clone(),
        title: intent.title.clone(),
        graph: intent.graph.clone(),
        initial_input: intent.initial_input.clone(),
        runtime: intent.runtime.clone(),
        environment: intent.environment.clone(),
        workspace: intent.workspace.clone(),
        source,
        context_sources: Vec::new(),
        submission_key: intent.submission_key.clone(),
    }
}

pub(crate) fn validate_local_environment(
    environment: Option<&openengine_cluster_protocol::RuntimeEnvironment>,
) -> Result<(), LocalCompositionError> {
    if let Some(environment) = environment {
        if !environment.context_repositories.is_empty() {
            return Err(LocalCompositionError::ContextRequiresTarget);
        }
        if !cfg!(any(target_os = "linux", target_os = "macos"))
            && (environment.setup.is_some()
                || environment.startup.is_some()
                || environment.teardown.is_some())
        {
            return Err(LocalCompositionError::EnvironmentScriptsUnavailable);
        }
    }
    Ok(())
}

/// Registered targets use their own PATH, independent of the interactive CLI override.
pub(crate) fn capture_registered_native_environment(
    invoking_directory: &Path,
) -> Result<BTreeMap<String, String>, LocalCompositionError> {
    let mut environment = capture_native_environment(invoking_directory)?;
    token_file::take_environment_field(&mut environment, PI_BIN_ENV);
    Ok(environment)
}

pub(crate) fn capture_local_native_environment(
    invoking_directory: &Path,
) -> Result<BTreeMap<String, String>, LocalCompositionError> {
    // A malformed local override would disappear from the UTF-8 snapshot and fall back to PATH.
    if std::env::var_os(PI_BIN_ENV).is_some_and(|value| value.to_str().is_none()) {
        return Err(LocalCompositionError::NativeEnvironment);
    }
    capture_native_environment(invoking_directory)
}

fn capture_native_environment(
    invoking_directory: &Path,
) -> Result<BTreeMap<String, String>, LocalCompositionError> {
    token_file::validate_caller_authority(|name| std::env::var_os(name))?;
    let mut environment = LocalHarnessEnvironment::new(
        crate::native_v2_capsule::provider_process::current_process_environment(),
    );
    resolve_relative_home_overrides(&mut environment, invoking_directory)?;
    crate::source_code_provider::adapters::core::network::ForgeNetwork::normalize_snapshot(
        &mut environment,
        invoking_directory,
    )
    .map_err(|_| LocalCompositionError::NativeEnvironment)?;
    Ok(environment.into_values())
}

/// Resolves native configuration directories against the invoking directory before detachment.
/// Harness children and trusted Git credential helpers can start in another workspace, so a
/// relative override must retain the invoking shell's location.
fn resolve_relative_home_overrides(
    environment: &mut LocalHarnessEnvironment,
    invoking_directory: &Path,
) -> Result<(), LocalCompositionError> {
    crate::harnesses::HarnessRegistry::local()
        .normalize_local(environment, invoking_directory)
        .map_err(LocalCompositionError::Harness)?;
    for name in ["GH_CONFIG_DIR", "GLAB_CONFIG_DIR", "AZURE_CONFIG_DIR"] {
        let Some(value) = environment.get_mut(name) else {
            continue;
        };
        let path = PathBuf::from(&*value);
        if path.is_relative() {
            *value = invoking_directory
                .join(path)
                .into_os_string()
                .into_string()
                .map_err(|_| LocalCompositionError::NativeEnvironment)?;
        }
    }
    Ok(())
}

/// A branch-independent identity proof for retrospective local history selection.
/// Runtime source admission still requires an exact attached source when delivery needs one.
pub(crate) fn local_memory_remote(
    workspace: &Path,
) -> Option<openengine_cluster_protocol::GitRemoteUrl> {
    source::select_remote(workspace, Path::new("git"), None).ok()
}

pub(crate) fn local_resolved_source(
    current_directory: &Path,
    git_program: &Path,
) -> Result<(PathBuf, Option<ResolvedSource>), LocalCompositionError> {
    let workspace = resolve_workspace(current_directory, git_program)?;
    let source = resolved_git_source(&workspace, git_program, None).ok();
    Ok((workspace, source))
}

fn git_line(
    git_program: &Path,
    workspace: &Path,
    arguments: &[&str],
) -> Result<String, LocalCompositionError> {
    let value = git_output(git_program, workspace, arguments)?;
    if value.is_empty() || value.contains(['\r', '\n', '\0']) {
        return Err(LocalCompositionError::Workspace);
    }
    Ok(value)
}

fn git_output(
    git_program: &Path,
    workspace: &Path,
    arguments: &[&str],
) -> Result<String, LocalCompositionError> {
    let mut command = Command::new(git_program);
    crate::native_v2_delivery::command::remove_repository_environment(&mut command);
    let output = command
        .arg("-C")
        .arg(workspace)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| LocalCompositionError::Workspace)?;
    if !output.status.success() || output.stdout.len() > MAX_GIT_OUTPUT_BYTES {
        return Err(LocalCompositionError::Workspace);
    }
    let value = String::from_utf8(output.stdout).map_err(|_| LocalCompositionError::Workspace)?;
    Ok(value.trim_end_matches(['\r', '\n']).to_owned())
}

/// Builds a local-user process candidate rooted in the existing workspace.
///
/// `storage` owns only provider session homes and controller state. No cleanup object is returned
/// because the existing workspace and every mutation within it remain user-owned.
///
/// Lane executables are checked first. The controller composes after any file restore and before
/// admission, so this is the check a restoring resume gets, against the restored workspace.
pub fn build_local_process_candidate(
    request: LocalProcessCandidateRequest<'_>,
) -> Result<Arc<dyn NodeRunner>, LocalCompositionError> {
    build_attributed_process_candidate(request, DeliveryAttribution::default(), None)
}

#[derive(Default)]
pub(crate) struct DeliveryAttribution {
    pub(crate) author: Option<openengine_cluster_protocol::CommitIdentity>,
    pub(crate) co_author: Option<openengine_cluster_protocol::CommitIdentity>,
}

pub(crate) fn build_attributed_process_candidate(
    request: LocalProcessCandidateRequest<'_>,
    attribution: DeliveryAttribution,
    mcp: Option<crate::harnesses::mcp::Inventory>,
) -> Result<Arc<dyn NodeRunner>, LocalCompositionError> {
    let admitted = request.admitted;
    check_lane_executables(
        &admitted.runtime,
        request.native_environment,
        request.workspace,
    )?;
    let prepared = crate::active_memory::runtime::PreparedActiveMemory::prepare(
        crate::active_memory::runtime::MemoryPreparation {
            admitted,
            workspace: request.workspace,
            storage: request.memory_storage,
        },
    );
    let hooks = prepared
        .as_ref()
        .ok()
        .and_then(|memory| memory.as_ref())
        .map(|memory| memory.hooks.clone());
    let failure = prepared.as_ref().err().map(|error| {
        crate::active_memory::runtime::initialization_diagnostic(request.memory_storage, error)
    });
    let mut runner = build_local_candidate_config(request, false, hooks, attribution)?;
    if let Some(inventory) = mcp {
        runner = runner.with_mcp(inventory);
    }
    Ok(match prepared {
        Ok(Some(memory)) => memory.wrap(admitted, runner),
        Ok(None) => Arc::new(runner),
        Err(_) => crate::active_memory::runtime::unavailable_memory(
            Arc::new(runner),
            failure.expect("failed preparation has a diagnostic"),
        ),
    })
}

pub(crate) fn build_local_owner_process_candidate(
    request: LocalProcessCandidateRequest<'_>,
) -> Result<Arc<NativeNodeRunner>, LocalCompositionError> {
    build_local_candidate_config(request, true, None, DeliveryAttribution::default()).map(Arc::new)
}

fn build_local_candidate_config(
    request: LocalProcessCandidateRequest<'_>,
    owner_scoped: bool,
    active_memory: Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>>,
    attribution: DeliveryAttribution,
) -> Result<NativeNodeRunner, LocalCompositionError> {
    validate_local_environment(request.admitted.environment.as_ref())?;
    if let Some(branch) = &request.local_branch {
        let git = find_local_executable("git", request.native_environment, request.workspace)
            .ok_or(LocalCompositionError::MissingDeliveryExecutable { executable: "git" })?;
        workspace::attach_run_branch(request.workspace, &git, branch)?;
    }
    let LocalProcessCandidateRequest {
        delivery_receipt,
        local_branch,
        admitted,
        delivery_run_id,
        adopt_existing_delivery,
        workspace,
        storage,
        memory_storage: _,
        github_token,
        github_token_file,
        delivery_validator,
        git_credentials,
        native_environment,
    } = request;
    let recovered_review = delivery_receipt
        .as_ref()
        .map(|output| {
            let mode = crate::native_v2_admission::delivery_mode(&admitted.graph.root)
                .ok_or(LocalCompositionError::ResolvedSource)?;
            let target = crate::native_v2_delivery::source_target(
                admitted
                    .source
                    .as_ref()
                    .ok_or(LocalCompositionError::ResolvedSource)?,
                mode,
            )
            .map_err(|_| LocalCompositionError::ResolvedSource)?;
            crate::native_v2_delivery::contract::review_from_recovery(
                output,
                mode,
                &target,
                local_branch
                    .as_deref()
                    .ok_or(LocalCompositionError::ResolvedSource)?,
            )
            .ok_or(LocalCompositionError::ResolvedSource)
        })
        .transpose()?;
    let runtime_home = storage.join("runtime");
    let review_binding_recorder = if owner_scoped {
        None
    } else {
        crate::native_v2_cli::local::review_binding_recorder(
            storage,
            workspace,
            local_branch.as_deref(),
            &delivery_run_id,
        )
        .map_err(|_| LocalCompositionError::Storage)?
    };
    prepare_private_directory(&runtime_home)?;
    let lanes = local_lanes(admitted, workspace, &runtime_home, native_environment)?;
    let required_capabilities =
        crate::native_v2_admission::delivery_capabilities(&admitted.graph.root);
    let delivery = if required_capabilities.is_empty() {
        None
    } else {
        let source = admitted
            .source
            .as_ref()
            .ok_or(LocalCompositionError::DeliverySourceRequired)?;
        let mode = crate::native_v2_admission::delivery_mode(&admitted.graph.root)
            .ok_or(LocalCompositionError::DeliverySourceRequired)?;
        let target = crate::native_v2_delivery::source_target(source, mode)
            .map_err(|_| LocalCompositionError::ResolvedSource)?;
        let git = local_delivery_git(native_environment, workspace)?;
        let config = NativeV2DeliveryConfig {
            local_branch,
            delivery_run_id: delivery_run_id.clone(),
            adopt_existing_delivery,
            git_identity: None,
            commit_identity: attribution.author,
            commit_co_author: attribution.co_author,
            workspace: workspace.to_owned(),
            git_program: git.clone(),
            target,
            poll: Default::default(),
        };
        let delivery = NativeV2CandidateDelivery::new(
            config,
            SourceDeliveryFactoryRequest {
                source,
                workspace,
                git_program: &git,
                gh_program: Path::new("gh"),
                home_directory: &runtime_home,
                private_directory: &runtime_home,
                git_identity: None,
                local_environment: Some(native_environment.clone()),
                forge_network: Default::default(),
                required_capabilities: &required_capabilities,
                operator_diagnostics: None,
            },
            git_credentials,
        )
        .map_err(|_| LocalCompositionError::ResolvedSource)?;
        Some(delivery)
    };
    let comment_delivery = local_comment_delivery(LocalCommentRequest {
        admitted,
        delivery_run_id: &delivery_run_id,
        storage,
        runtime_home: &runtime_home,
        network: native_environment,
    })?;
    let config = NativeV2CandidateConfig {
        active_memory,
        comment_delivery,
        lanes,
        workspace: workspace.to_owned(),
        delivery,
    };
    let live = crate::native_v2_request::has_live_file_answers(&admitted.graph.root);
    let roots = if let Some(state) = storage.parent().and_then(Path::parent) {
        crate::native_v2_cli::files::run_input_files(state, live)
            .map_err(|_| LocalCompositionError::Storage)?
            .map(|files| files.file_input_authority_roots(&delivery_run_id))
            .transpose()
            .map_err(|_| LocalCompositionError::Storage)?
    } else {
        None
    };
    if owner_scoped {
        build_local_owner_native_v2_candidate(
            admitted,
            config,
            TrustedDeliveryCapabilities {
                issues: local_issue_delivery(
                    admitted,
                    &delivery_run_id,
                    storage,
                    native_environment,
                )?,
                script_effects_root: storage
                    .parent()
                    .and_then(Path::parent)
                    .map(|root| root.join("script-effects")),
                local_git_environment: Some(native_environment.clone()),
                ..Default::default()
            },
        )
        .map(|runner| runner.with_file_inputs(roots.unwrap_or_default()))
        .map_err(Into::into)
    } else {
        build_local_native_v2_candidate_with_authority(
            admitted,
            config,
            TrustedDeliveryCapabilities {
                issues: local_issue_delivery(
                    admitted,
                    &delivery_run_id,
                    storage,
                    native_environment,
                )?,
                review_binding_recorder,
                recovered_review,
                token: github_token.map(Arc::<str>::from),
                token_file: github_token_file,
                validator: delivery_validator,
                hosted_scripts: None,
                script_effects_root: storage
                    .parent()
                    .and_then(Path::parent)
                    .map(|root| root.join("script-effects")),
                local_git_environment: Some(native_environment.clone()),
            },
        )
        .map(|runner| runner.with_file_inputs(roots.unwrap_or_default()))
        .map_err(Into::into)
    }
}

fn local_lanes(
    admitted: &AdmittedRun,
    workspace: &Path,
    runtime_home: &Path,
    native_environment: &BTreeMap<String, String>,
) -> Result<Vec<NativeV2HarnessConfig>, LocalCompositionError> {
    use crate::harnesses::{HarnessBuildContext, HarnessHost, HarnessRegistry};
    let native = LocalHarnessEnvironment::new(native_environment.clone());
    let environment =
        LocalHarnessEnvironment::new(token_file::provider_environment(native_environment));
    let search_path = local_search_path(&environment);
    let registry = HarnessRegistry::local();
    admitted
        .runtime
        .lanes()
        .into_iter()
        .map(|lane| {
            let descriptor = registry.descriptor(&lane)?;
            let executable = local_program(descriptor, &native)?.into();
            registry
                .configure(HarnessBuildContext {
                    lane,
                    workspace: workspace.to_owned(),
                    runtime_home: runtime_home.to_owned(),
                    executable,
                    prefix_arguments: Vec::new(),
                    search_path: search_path.clone(),
                    base_environment: BTreeMap::new(),
                    host: HarnessHost::Local {
                        home: current_user_home(&environment),
                        environment: environment.clone(),
                    },
                })
                .map_err(LocalCompositionError::from)
        })
        .collect()
}

pub(crate) fn local_search_path(environment: &LocalHarnessEnvironment) -> String {
    environment
        .get("PATH")
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_else(|| default_search_path(environment))
}

pub(crate) fn search_path_depends_on_working_directory(
    native_environment: &BTreeMap<String, String>,
) -> bool {
    let search_path = local_search_path(&LocalHarnessEnvironment::new(native_environment.clone()));
    std::env::split_paths(&search_path).any(|entry| entry.is_relative())
}

fn find_local_executable(
    executable: &str,
    native_environment: &BTreeMap<String, String>,
    working_directory: &Path,
) -> Option<PathBuf> {
    let search_path = local_search_path(&LocalHarnessEnvironment::new(native_environment.clone()));
    let lookup = BTreeMap::from([("PATH".to_owned(), search_path)]);
    crate::execution::platform::find_executable(executable, &lookup, working_directory)
}

/// Keep the default bare command for native PATH lookup. An explicit Pi path is a single
/// executable, never a command line or a hint that can silently fall back to another binary.
fn local_program<'a>(
    descriptor: &crate::harnesses::HarnessDescriptor,
    native: &'a LocalHarnessEnvironment,
) -> Result<&'a str, LocalCompositionError> {
    if descriptor.id == "pi"
        && let Some(program) = native.get(PI_BIN_ENV)
    {
        let path = Path::new(program);
        if !path.is_absolute()
            || crate::execution::platform::find_executable(program, &BTreeMap::new(), Path::new(""))
                .as_deref()
                != Some(path)
        {
            return Err(LocalCompositionError::InvalidPiExecutable);
        }
        return Ok(program);
    }
    Ok(descriptor.executable)
}

/// Checks each lane's local executable before dispatch.
pub(crate) fn check_lane_executables(
    runtime: &RuntimePlan,
    native_environment: &BTreeMap<String, String>,
    working_directory: &Path,
) -> Result<(), LocalCompositionError> {
    let registry = crate::harnesses::HarnessRegistry::local();
    registry.validate_runtime(runtime)?;
    let native = LocalHarnessEnvironment::new(native_environment.clone());
    for lane in runtime.lanes() {
        let descriptor = registry.descriptor(&lane)?;
        let program = local_program(descriptor, &native)?;
        if find_local_executable(program, native_environment, working_directory).is_none() {
            return Err(LocalCompositionError::MissingLaneExecutable {
                lane,
                executable: descriptor.executable,
            });
        }
    }
    Ok(())
}

/// Local admission probes each distinct native executable before dispatching any lane.
pub(crate) async fn check_lane_versions(
    runtime: &RuntimePlan,
    native_environment: &BTreeMap<String, String>,
    working_directory: &Path,
    preparation: Option<crate::native_v2_portable_controller::RuntimePreparation>,
) -> Result<(), LocalCompositionError> {
    check_lane_executables(runtime, native_environment, working_directory)?;
    let registry = crate::harnesses::HarnessRegistry::local();
    let native = LocalHarnessEnvironment::new(native_environment.clone());
    let search_path = local_search_path(&native);
    let mut checked = std::collections::BTreeSet::new();
    for lane in runtime.lanes() {
        let Some(version) = registry.cli_version(&lane)? else {
            continue;
        };
        let descriptor = registry.descriptor(&lane)?;
        let program = local_program(descriptor, &native)?;
        let path = find_local_executable(program, native_environment, working_directory)
            .ok_or_else(|| LocalCompositionError::MissingLaneExecutable {
                lane: lane.clone(),
                executable: descriptor.executable,
            })?;
        if checked.insert(path.clone()) {
            let mut version = *version;
            // Only selected MCP nodes need the newer native extension API
            // or the split Antigravity configuration and account directories.
            if runtime.nodes().values().any(|node| {
                !node.mcp().is_empty()
                    && runtime
                        .effective_lane(node)
                        .is_some_and(|effective| effective.harness == lane.harness)
            }) {
                let minimum = match lane.harness_name() {
                    "pi" => [1, 10, 0],
                    "antigravity" => [1, 6, 1],
                    _ => version.minimum,
                };
                version.minimum = version.minimum.max(minimum);
            }
            version
                .check_local(
                    &lane.to_string(),
                    crate::harnesses::cli_version::LocalCliContext {
                        executable: &path,
                        native: &native,
                        search_path: &search_path,
                        workspace: working_directory,
                        stopping: preparation.as_ref().map(|control| control.stopping.clone()),
                        preparation_deadline: preparation.as_ref().map(|control| control.deadline),
                    },
                )
                .await
                .map_err(|mut detail| {
                    if program != descriptor.executable {
                        detail = detail.replace(program, PI_BIN_ENV);
                    }
                    LocalCompositionError::UnsupportedLaneVersion(detail)
                })?;
        }
    }
    Ok(())
}

/// Pin the executable from the caller's search path before the controller clears its environment.
pub(crate) fn local_delivery_git(
    native_environment: &BTreeMap<String, String>,
    working_directory: &Path,
) -> Result<PathBuf, LocalCompositionError> {
    find_local_executable("git", native_environment, working_directory)
        .ok_or(LocalCompositionError::MissingDeliveryExecutable { executable: "git" })
}

/// Checks that the programs the submission's delivery runs are on the captured search path.
pub(crate) fn check_delivery_executables(
    submission: &RunSubmission,
    native_environment: &BTreeMap<String, String>,
    working_directory: &Path,
) -> Result<(), LocalCompositionError> {
    if !crate::native_v2_admission::named_comment(&submission.runtime)? {
        crate::native_v2_admission::resolve_comment_input_at(
            &submission.graph.root,
            &submission.initial_input,
            submission
                .source
                .as_ref()
                .and_then(|source| source.remote.as_ref())
                .and_then(|remote| remote.forge.as_ref()),
        )?;
    }
    let required = crate::native_v2_admission::delivery_capabilities(&submission.graph.root);
    match &submission.source {
        Some(_) if !required.is_empty() => {
            local_delivery_git(native_environment, working_directory).map(drop)
        }
        _ => Ok(()),
    }
}

fn current_user_home(environment: &LocalHarnessEnvironment) -> Option<PathBuf> {
    environment
        .user_home()
        .map(PathBuf::from)
        .or_else(crate::execution::platform::user_home)
}

fn default_search_path(environment: &LocalHarnessEnvironment) -> String {
    #[cfg(windows)]
    {
        environment
            .get("SystemRoot")
            .filter(|value| !value.is_empty())
            .map(|root| format!(r"{root}\System32;{root}"))
            .unwrap_or_else(|| r"C:\Windows\System32;C:\Windows".to_owned())
    }
    #[cfg(not(windows))]
    {
        let _ = environment;
        DEFAULT_SEARCH_PATH.to_owned()
    }
}

fn prepare_private_directory(path: &Path) -> Result<(), LocalCompositionError> {
    crate::execution::platform::private_directory(path).map_err(|_| LocalCompositionError::Storage)
}

#[cfg(test)]
#[path = "native_v2_local/tests.rs"]
mod contract_tests;

struct LocalCommentRequest<'a> {
    admitted: &'a AdmittedRun,
    delivery_run_id: &'a RunId,
    storage: &'a Path,
    runtime_home: &'a Path,
    network: &'a BTreeMap<String, String>,
}

fn local_comment_delivery(
    request: LocalCommentRequest<'_>,
) -> Result<Option<NativeV2CandidateCommentDelivery>, LocalCompositionError> {
    let LocalCommentRequest {
        admitted,
        delivery_run_id,
        storage,
        runtime_home,
        network,
    } = request;
    use crate::native_v2_comment_delivery::{
        LocalCommentPublicationStore, NativeV2CommentDeliveryConfig,
    };
    use crate::source_code_provider::adapters::core::GhCliAuthorityConfig;
    let Some(input) =
        crate::native_v2_admission::comment_target(&admitted.graph.root, &admitted.initial_input)?
    else {
        return Ok(None);
    };
    let config = GhCliAuthorityConfig::hosted(runtime_home.to_owned());
    let authority =
        crate::native_v2_comment_delivery::CommentAuthority::select(config, network, admitted)
            .map_err(|_| LocalCompositionError::ResolvedSource)?;
    let state = storage
        .parent()
        .and_then(Path::parent)
        .ok_or(LocalCompositionError::Workspace)?
        .join("comment-publications");
    prepare_private_directory(&state)?;
    Ok(Some(NativeV2CandidateCommentDelivery {
        config: NativeV2CommentDeliveryConfig {
            delivery_run_id: delivery_run_id.clone(),
            expected_url: input.url.to_owned(),
            expected_review_scope: input.review_scope,
            source_revision: admitted
                .source
                .as_ref()
                .map(|source| source.revision.as_str().to_owned()),
        },
        authority,
        store: Arc::new(LocalCommentPublicationStore::new(
            state.join(format!("{}.json", delivery_run_id.as_str())),
        )),
    }))
}

fn local_issue_delivery(
    admitted: &AdmittedRun,
    lineage: &RunId,
    storage: &Path,
    environment: &BTreeMap<String, String>,
) -> Result<Option<Arc<crate::native_v2_issue_delivery::IssueDriver>>, LocalCompositionError> {
    use crate::native_v2_issue_delivery::{has_issues, IssueDriver, LocalIssuePublicationStore};
    if !has_issues(admitted) {
        return Ok(None);
    }
    let root = storage
        .parent()
        .and_then(Path::parent)
        .ok_or(LocalCompositionError::Storage)?
        .join("issue-publications")
        .join(lineage.as_str());
    let adapter = IssueDriver::new(
        admitted,
        Arc::new(LocalIssuePublicationStore::new(root)),
        crate::source_code_provider::adapters::core::network::ForgeNetwork::from_snapshot(
            environment,
        ),
        lineage,
    );
    Ok(Some(Arc::new(adapter)))
}
