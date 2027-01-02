use std::collections::BTreeMap;
use std::cell::Cell;
use std::ffi::OsString;
use std::fmt;
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::pin::Pin;

use openengine_cluster_protocol::{
    GraphProfile, GraphSpec, UniformRuntimePlan, IdempotencyKey, NodeRuntimeBinding,
    RunConnectionValues, RunSubmitResult, RunConnectionRequirements, RuntimePlan,
    StaticConnectionValues,
};

use super::super::{
    BuiltinGraphTemplate, CliOutcome, NativeV2CliBackend, NativeV2CliCommand, NativeV2CliError,
    PreparedRunRequest, RunCommand, RunGraph, RunRuntime, RunSelection, TargetRunIntent,
    SchemaCommand, TemplateDelivery,
};
use super::{CliExecutionContext, write_json};
use crate::native_v2_admission::{DeliveryPolicy, NativeV2Admission};
use crate::native_v2_candidate::{ProviderAccessPlacement, materialize_provider_access};

#[path = "submission/profiles.rs"]
mod profiles;
#[path = "submission/review_input.rs"]
mod review_input;

#[path = "named_source.rs"]
mod named_source;
pub(super) use profiles::{load_profile, require_supported_placement, validate_profile};
use profiles::{ResolvedRunProfile, materialize_profile, resolve_run_profile};

#[path = "submission/direct.rs"]
mod direct;

struct SubmissionInput {
    direct: Option<direct::Selection>,
    deferred_provider_access: bool,
    /// Input prepared from `--task-from`. A review also fixes its source; a change does not.
    initial_input: Option<serde_json::Value>,
    review_source: Option<openengine_cluster_protocol::ResolvedSource>,
    environment: Option<openengine_cluster_protocol::RuntimeEnvironment>,
}

impl SubmissionInput {
    fn capture(run: &RunCommand) -> Result<Self, NativeV2CliError> {
        Ok(Self {
            direct: None,
            deferred_provider_access: false,
            initial_input: None,
            review_source: None,
            environment: read_run_environment(&run.environment)?,
        })
    }
}

/// Executes commands that need no target registry, credentials, or controller state.
/// Retains parsed file definitions on the command for subsequent execution.
pub async fn try_execute_native_v2_preflight(
    command: &mut NativeV2CliCommand,
    output: &mut impl Write,
) -> Result<Option<CliOutcome>, NativeV2CliError> {
    let environment = |name: &str| std::env::var_os(name);
    try_execute_native_v2_preflight_with_environment(command, output, &environment).await
}

pub(crate) async fn try_execute_native_v2_preflight_with_environment<F>(
    command: &mut NativeV2CliCommand,
    output: &mut impl Write,
    environment: F,
) -> Result<Option<CliOutcome>, NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
{
    if let Some(result) = super::steering::try_publish(command, &environment).await? {
        write_json(output, &result)?;
        return Ok(Some(CliOutcome::Completed));
    }
    if matches!(command, NativeV2CliCommand::Update) {
        return super::super::update::execute(output).await.map(Some);
    }
    if let NativeV2CliCommand::Memory(command) = command
        && command.is_local()
    {
        let result = super::super::memory::execute(command).await?;
        write_json(output, &result)?;
        return Ok(Some(CliOutcome::Completed));
    }
    preflight_definition_files(command)?;
    let NativeV2CliCommand::Run(run) = command else {
        return Ok(None);
    };
    validate_inline_run(run, output, environment).await
}

fn preflight_definition_files(command: &mut NativeV2CliCommand) -> Result<(), NativeV2CliError> {
    match command {
        NativeV2CliCommand::Run(run) => {
            if let RunSelection::Inline { graph, runtime } = &mut run.selection {
                profiles::retain_profile_files(graph, runtime)?;
            }
        }
        NativeV2CliCommand::ProfileSet(super::super::ProfileSetCommand {
            graph, runtime, ..
        }) => {
            profiles::retain_profile_files(graph, runtime)?;
        }
        NativeV2CliCommand::Resume(command) => {
            if let Some(runtime) = &mut command.runtime {
                *runtime = RunRuntime::Parsed(Box::new(read_runtime(runtime)?));
            }
        }
        _ => {}
    }
    Ok(())
}

async fn validate_inline_run<F>(
    run: &RunCommand,
    output: &mut impl Write,
    environment: F,
) -> Result<Option<CliOutcome>, NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
{
    if !run.validate_only {
        return Ok(None);
    }
    if matches!(run.input, super::super::RunInput::TaskFrom { .. }) {
        return Ok(None);
    }
    let RunSelection::Inline { graph, runtime } = &run.selection else {
        return Ok(None);
    };
    let (graph, runtime) = materialize_profile(graph, runtime, run.target.as_deref()).await?;
    // New runtime bindings require read-only discovery on named targets.
    if run.target.is_some() && needs_runtime_discovery(&runtime) {
        return Ok(None);
    }
    prepare_validated_submission_with_environment(
        run,
        ResolvedRunProfile {
            profile_name: None,
            graph,
            runtime,
            remote_selector: None,
        },
        environment,
        SubmissionInput::capture(run)?,
    )
    .await?;
    write_json(output, &serde_json::json!({ "valid": true }))?;
    Ok(Some(CliOutcome::Completed))
}

pub fn try_execute_native_v2_static(
    command: &NativeV2CliCommand,
    output: &mut impl Write,
) -> Result<Option<CliOutcome>, NativeV2CliError> {
    try_execute_native_v2_static_with_terminal(command, output, false)
}

/// Executes static commands with an explicit output destination capability.
/// Callers writing to stdout supply its terminal status; other writers default to JSON.
pub fn try_execute_native_v2_static_with_terminal(
    command: &NativeV2CliCommand,
    output: &mut impl Write,
    is_terminal: bool,
) -> Result<Option<CliOutcome>, NativeV2CliError> {
    if let Some(text) = command.product_info() {
        output.write_all(text.as_bytes())?;
        output.flush()?;
        return Ok(Some(CliOutcome::Completed));
    }
    let outcome = match command {
        NativeV2CliCommand::Effect(command) => {
            let root = crate::native_v2_cli::default_local_state_root()?.join("script-effects");
            write_json(
                output,
                &crate::script_effects::inspect_or_confirm(&root, command)?,
            )?;
            CliOutcome::Completed
        }
        NativeV2CliCommand::StackValidate { file } => {
            return super::stacks::validate_file(file, output).map(Some);
        }
        NativeV2CliCommand::TemplateList => execute_template_list(output)?,
        NativeV2CliCommand::Schema(command) => {
            let schema = match command {
                SchemaCommand::Graph => schemars::schema_for!(GraphSpec),
                SchemaCommand::Runtime => schemars::schema_for!(RuntimePlan),
            };
            write_json(output, &schema)?;
            CliOutcome::Completed
        }
        NativeV2CliCommand::TemplateShow {
            template,
            delivery,
            json,
        } => execute_template_show(*template, *delivery, is_terminal && !json, output)?,
        _ => return Ok(None),
    };
    Ok(Some(outcome))
}

fn execute_template_list(output: &mut impl Write) -> Result<CliOutcome, NativeV2CliError> {
    let names = BuiltinGraphTemplate::all()
        .iter()
        .map(|template| template.name())
        .collect::<Vec<_>>();
    write_json(output, &names)?;
    Ok(CliOutcome::Completed)
}

fn execute_template_show(
    template: BuiltinGraphTemplate,
    delivery: TemplateDelivery,
    tree: bool,
    output: &mut impl Write,
) -> Result<CliOutcome, NativeV2CliError> {
    let graph = template
        .materialize(delivery)
        .map_err(|error| NativeV2CliError::Usage(error.to_string()))?;
    if tree {
        writeln!(output, "{} (delivery: {delivery})", template.name())?;
        super::graph_tree::write_graph_tree(&graph, output)?;
        output.flush()?;
    } else {
        write_json(output, &graph)?;
    }
    Ok(CliOutcome::Completed)
}

fn prepare_submission_with_environment<F>(
    run: &RunCommand,
    mut resolved: ResolvedRunProfile,
    available: F,
    input: SubmissionInput,
) -> Result<(PreparedRunRequest, Option<direct::Selection>), NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let placement = if run.target.is_some() {
        ProviderAccessPlacement::Contained
    } else {
        ProviderAccessPlacement::Local
    };
    if run.target.as_deref() == Some("platform")
        && resolved.runtime.execution_bindings().any(|node| {
            node.harness_config()
                .is_some_and(crate::native_v2_codex::is_chatgpt)
        })
    {
        return Err(NativeV2CliError::Usage(
            "ChatGPT authentication requires a direct Docker or Helm target".into(),
        ));
    }
    if !input.deferred_provider_access && input.direct.is_none() {
        materialize_provider_access(&mut resolved.runtime, placement)
            .map_err(|error| NativeV2CliError::Usage(error.to_string()))?;
    }
    let initial_input = match (input.initial_input, &run.input) {
        (Some(prepared), _) => prepared,
        (None, super::super::RunInput::File(path)) => read_json("input", path)?,
        (None, super::super::RunInput::TaskFrom { .. }) => {
            return Err(NativeV2CliError::Usage(
                "--task-from input was not resolved".to_owned(),
            ));
        }
    };
    let profile = resolved.remote_selector.take();
    let intent = prepare_intent(run, resolved, initial_input, input.environment)?;
    if run.target.is_none() {
        crate::native_v2_local::validate_local_environment(intent.environment.as_ref())
            .map_err(|error| NativeV2CliError::Usage(error.to_string()))?;
    }
    let (connections, github_token) =
        submission_credentials(run, &intent, &available, input.direct.is_some())?;
    let request = PreparedRunRequest {
        direct_credentials: None,
        environment_ref: match &run.environment {
            Some(crate::native_v2_cli::RunEnvironmentInput::Saved(value)) => Some(value.clone()),
            _ => None,
        },
        requests: run.requests,
        run_id: openengine_cluster_protocol::RunId::new(uuid::Uuid::now_v7().to_string()),
        intent,
        connections,
        github_token,
        git_credentials: None,
        cwd: run.cwd.clone(),
        worktree: run.worktree,
        context_sources: Vec::new(),
        source_connection: run.source_connection.clone(),
        source: input
            .review_source
            .map(|resolved| super::super::NamedRunSource {
                resolved,
                dirty: false,
            }),
        profile,
    };
    Ok((request, input.direct))
}

fn submission_credentials<F>(
    run: &RunCommand,
    intent: &TargetRunIntent,
    available: &F,
    direct: bool,
) -> Result<(RunConnectionValues, Option<String>), NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
{
    // Validation checks the opt-in precondition too, so it fails exactly when submission would.
    let github_token = GitHubTokenScope::new(run.target.is_some(), run.forward_github_token)
        .forwarded_token(available)?;
    if run.validate_only {
        return Ok((RunConnectionValues::new(), None));
    }
    // Direct routing uses the final union of runtime, environment, source and delivery fields.
    let connections = if direct {
        RunConnectionValues::new()
    } else {
        select_connections(&intent.runtime, intent.environment.as_ref(), available)?
    };
    // A source-free publisher uses its declared node connection. There is no Git transport.
    Ok((
        connections,
        github_token.filter(|_| run.workspace.is_none()),
    ))
}

async fn prepare_validated_submission_with_environment<F>(
    run: &RunCommand,
    resolved: ResolvedRunProfile,
    available: F,
    input: SubmissionInput,
) -> Result<PreparedRunRequest, NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
{
    // Every value sent to the controller is read through this one environment.
    let outbound =
        GitHubTokenScope::new(run.target.is_some(), run.forward_github_token).outbound(&available);
    let review = input.review_source.is_some();
    let (mut params, direct) =
        prepare_submission_with_environment(run, resolved, &outbound, input)?;
    if run.target.is_none() && review {
        review_input::validate_local(&mut params).await?;
    }
    // Only a saved selector can delegate expansion/admission to the host. A local validation
    // cannot prove an unresolved remote dependency graph without that host-owned operation.
    let host_expands = params.profile.is_some()
        && super::super::LocalRunProfileStore::has_imports(&params.intent.graph);
    if host_expands && run.validate_only {
        return Err(NativeV2CliError::Usage(
            "saved profiles with imports require host admission; --validate-only cannot validate remote imports".into(),
        ));
    }
    if !host_expands {
        let harnesses = crate::harnesses::HarnessRegistry::local();
        let mut context = crate::native_v2_admission::NativeV2AdmissionContext::new(
            &harnesses,
            DeliveryPolicy::Optional,
        );
        // Pure preflight checks shape; discovery and authoritative admission prove host support.
        context.request_inbox = run.target.is_some();
        NativeV2Admission
            .validate_intent_with_context(&params.intent, context)
            .await
            .map_err(NativeV2CliError::InvalidRun)?;
    }
    if run.target.is_some() && params.intent.runtime.has_script_effects() {
        return Err(NativeV2CliError::Usage(
            openengine_cluster_protocol::SCRIPT_EFFECTS_LOCAL_ONLY.into(),
        ));
    }
    if run.target.is_none() {
        // Resolve a copy: omitted and explicit sizes remain distinct idempotency inputs.
        let mut runtime = params.intent.runtime.clone();
        runtime.inherit_environment_size(params.intent.environment.as_ref());
        crate::native_v2_admission::resolve_runtime_size(
            &mut runtime,
            &crate::native_v2_hosting::host_run_sizes(),
        )
        .map_err(NativeV2CliError::InvalidRun)?;
    }
    crate::native_v2_cli::local::native_forge::select_local_source(run, &mut params)?;
    validate_local_only_workspace(run, &params)?;
    resolve_named_source(run, &mut params, (&outbound, &available), direct.as_ref()).await?;
    if let Some(selection) = direct {
        selection.finish(&mut params, &outbound)?;
    } else {
        materialize_named_delivery_access(run, &mut params, &outbound)?;
    }
    Ok(params)
}

fn materialize_named_delivery_access<F>(
    run: &RunCommand,
    request: &mut PreparedRunRequest,
    available: &F,
) -> Result<(), NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
{
    if run.target.is_none() || run.validate_only {
        return Ok(());
    }
    let mut submission = crate::native_v2_local::local_submission(
        &request.intent,
        request
            .source
            .as_ref()
            .map(|source| source.resolved.clone()),
    );
    crate::native_v2_admission::materialize_delivery_access(&mut submission)
        .map_err(NativeV2CliError::InvalidRun)?;
    request.intent.runtime = submission.runtime.clone();
    let missing = submission
        .runtime
        .connection_requirements()
        .into_iter()
        .filter(|(key, _)| !request.connections.contains_key(key))
        .map(|(key, fields)| (key, fields.into_iter().collect()))
        .collect();
    request
        .connections
        .extend(select_connection_requirements(missing, available)?);
    Ok(())
}

/// Token for local `ls-remote` calls that pin source and context branches.
///
/// A token already in the request is reused. Otherwise the shell's `GH_TOKEN` is read, since this
/// lookup runs in this process and never sends the value to the target.
fn branch_tip_lookup_token(
    run: &RunCommand,
    params: &PreparedRunRequest,
    shell: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<String>, NativeV2CliError> {
    let has_context = params
        .intent
        .environment
        .as_ref()
        .is_some_and(|environment| !environment.context_repositories.is_empty());
    if params.github_token.is_some()
        || run.target.is_none()
        || run.validate_only
        || (!has_context && (params.source.is_some() || run.revision.is_some()))
    {
        return Ok(params.github_token.clone());
    }
    read_github_token(shell)
}

/// Resolves the named run's source. `outbound` supplies values sent to the target; `shell` is
/// read only for the local branch-tip lookup, whose token never leaves this process.
async fn resolve_named_source<F, S>(
    run: &RunCommand,
    params: &mut PreparedRunRequest,
    (outbound, shell): (&F, &S),
    direct: Option<&direct::Selection>,
) -> Result<(), NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
    S: Fn(&str) -> Option<OsString>,
{
    if params.intent.workspace.is_some() {
        return Ok(());
    }
    let required_capabilities =
        crate::native_v2_admission::delivery_capabilities(&params.intent.graph.root);
    let lookup_token = branch_tip_lookup_token(run, params, shell)?;
    if let Some(source) = &params.source {
        if direct.is_some()
            && source
                .resolved
                .remote
                .as_ref()
                .and_then(|r| r.connection.as_ref())
                != run.source_connection.as_ref()
        {
            return Err(NativeV2CliError::Usage(
                "resolved Git credentials differ from the selected source connection".into(),
            ));
        }
        params.git_credentials = named_source::source_credentials(
            source.resolved.remote.as_ref(),
            &params.connections,
            outbound,
        )?;
        select_source_connections(params)?;
    }
    if params.source.is_none()
        && let Some(selected) = named_source::resolve(
            named_source::NamedSourceRequest {
                store: direct.map(|d| d.store.as_path()),
                run,
                token: lookup_token.as_deref(),
                provided: &params.connections,
                required_capabilities: &required_capabilities,
            },
            outbound,
        )
        .await?
    {
        params.git_credentials = selected.git_credentials;
        params.source = Some(selected.source);
        let source = params.source.as_ref().map(|source| &source.resolved);
        crate::native_v2_admission::validate_source_delivery(source, &params.intent.graph)
            .map_err(NativeV2CliError::InvalidRun)?;
        select_source_connections(params)?;
    }
    let context_token = match direct {
        Some(selection) => context_credentials(params, &selection.store, lookup_token)?,
        None => lookup_token,
    };
    named_source::resolve_context_sources(run, params, context_token.as_deref()).await
}

// Context refs need local read access even when the primary revision was already pinned.
// This lookup grants no forwarding authority. Context sources must share the primary origin.
fn context_credentials(
    params: &mut PreparedRunRequest,
    store: &Path,
    token: Option<String>,
) -> Result<Option<String>, NativeV2CliError> {
    use super::credential_routing::{github_checkout, lookup_git};
    let Some(source) = &params.source else {
        return Ok(None);
    };
    if params
        .intent
        .environment
        .as_ref()
        .is_none_or(|env| env.context_repositories.is_empty())
    {
        return Ok(None);
    }
    if github_checkout(&source.resolved) {
        if token.is_some() {
            return Ok(token);
        }
        return crate::native_v2_cli::local::connections::optional_github_token(store)?
            .map(validate_github_token)
            .transpose();
    }
    if params.git_credentials.is_none()
        && let Some(remote) = &source.resolved.remote
    {
        params.git_credentials = lookup_git(store, remote)?;
    }
    Ok(None)
}

fn validate_local_only_workspace(
    run: &RunCommand,
    params: &PreparedRunRequest,
) -> Result<(), NativeV2CliError> {
    if run.target.is_none() && run.validate_only {
        validate_local_workspace(params)?;
    }
    Ok(())
}

fn validate_local_workspace(params: &PreparedRunRequest) -> Result<(), NativeV2CliError> {
    let invoking = std::env::current_dir()
        .map_err(|_| NativeV2CliError::Usage("invoking folder is unavailable".to_owned()))?;
    let (workspace, _) =
        crate::native_v2_local::prepare_local_source(params, &invoking, Path::new("git"))
            .map_err(|error| NativeV2CliError::Usage(error.to_string()))?;
    let state = crate::native_v2_cli::default_local_state_root()?;
    crate::native_v2_local::validate_workspace_state(&workspace, &state)
        .map_err(|error| NativeV2CliError::Usage(error.to_string()))
}

fn select_source_connections(params: &mut PreparedRunRequest) -> Result<(), NativeV2CliError> {
    let Some(source) = params.source.as_ref() else {
        return Ok(());
    };
    if !crate::native_v2_candidate::is_github_com_source(&source.resolved) {
        params.github_token = None;
    }
    let Some(remote) = source.resolved.remote.as_ref() else {
        return Ok(());
    };
    let (Some(key), Some(credentials)) = (&remote.connection, &params.git_credentials) else {
        return Ok(());
    };
    let mut values = credentials
        .connection_values()
        .map_err(|error| NativeV2CliError::Usage(error.to_string()))?
        .as_map()
        .clone();
    if let Some(selected) = params.connections.get(key) {
        values.extend(selected.as_map().clone());
    }
    params.connections.insert(
        key.clone(),
        StaticConnectionValues::new(values)
            .map_err(|error| NativeV2CliError::Usage(error.to_string()))?,
    );
    Ok(())
}

pub(super) enum RunSubmission {
    Interrupted,
    Validated,
    Submitted {
        receipt: RunSubmitResult,
        interrupted: bool,
    },
}

pub(super) async fn submit_run<B, W, D>(
    run: &RunCommand,
    context: &CliExecutionContext<'_, B>,
    mut detach: Pin<&mut D>,
    output: &mut W,
) -> Result<RunSubmission, NativeV2CliError>
where
    B: NativeV2CliBackend,
    W: Write,
    D: Future<Output = ()> + ?Sized,
{
    validate_workspace_options(run)?;
    let params = tokio::select! {
        biased;
        () = detach.as_mut() => return Ok(RunSubmission::Interrupted),
        result = async {
            let retry = profiles::ProfileRetry::open(run, context.backend).await?;
            let mut resolved = match retry.as_ref().map(|retry| retry.read()).transpose()?.flatten() {
                Some(resolved) => resolved,
                None => resolve_run_profile(run, context.backend).await?,
            };
            let frozen = retry.as_ref().map(|_| resolved.clone());
            let mut input =
                review_input::resolve(run, &resolved, context.backend, context.environment)
                    .await?;
            // Validation of a portable profile needs no provider credentials or target registry.
            if !run.validate_only && let Some(target) = run.target.as_deref() {
                if resolved.remote_selector.is_none()
                    && !matches!(run.environment, Some(crate::native_v2_cli::RunEnvironmentInput::Saved(_)))
                    && let Some(capabilities) = context.backend.execution_capabilities(target).await?
                {
                    input.direct = Some(direct::Selection::prepare(capabilities, &mut resolved.runtime, input.environment.as_ref())?);
                } else if resolved.runtime.execution_bindings().any(|binding| {
                    matches!(binding, openengine_cluster_protocol::NodeRuntimeBinding::Agent { .. })
                }) {
                    input.deferred_provider_access = context.backend.defers_provider_access(target).await?;
                }
            }
            let params = prepare_validated_submission_with_environment(
                run,
                resolved,
                context.environment,
                input,
            )
            .await?;
            // Inline submissions check their runtime in transport. A saved-profile request
            // sends only its selector, and validation never submits a request.
            if (run.validate_only || params.profile.is_some()) && needs_runtime_discovery(&params.intent.runtime)
                && let Some(target) = run.target.as_deref()
            {
                context.backend.validate_runtime_capabilities(target, &params.intent.runtime).await?;
            }
            if let Some((retry, frozen)) = retry.zip(frozen) {
                retry.save(&frozen)?;
            }
            Ok::<_, NativeV2CliError>(params)
        } => result?,
    };
    if run.validate_only {
        return Ok(RunSubmission::Validated);
    }
    let source_record = named_source_record(run, &params);
    let submission_polled = Cell::new(false);
    let submission = async {
        // Once polled, the backend may cross an irreversible admission boundary before yielding.
        // Preserve this exact future so an interrupt cannot orphan an admitted run's receipt.
        submission_polled.set(true);
        context
            .backend
            .run_submit(run.target.as_deref(), params)
            .await
    };
    tokio::pin!(submission);
    let (receipt, interrupted) = tokio::select! {
        biased;
        () = detach.as_mut() => {
            if !submission_polled.get() {
                return Ok(RunSubmission::Interrupted);
            }
            (submission.await?, true)
        }
        result = submission.as_mut() => (result?, false),
    };
    if let Some(record) = source_record {
        write_json(output, &record)?;
    }
    Ok(RunSubmission::Submitted {
        receipt,
        interrupted,
    })
}

fn named_source_record(run: &RunCommand, params: &PreparedRunRequest) -> Option<serde_json::Value> {
    let target = run.target.as_ref()?;
    let source = params.source.as_ref()?;
    let resolved = &source.resolved;
    Some(serde_json::json!({
        "target": target,
        "source": format!(
            "{}@{}#{}",
            resolved.repository.as_str(),
            resolved.branch.as_str(),
            resolved.revision.as_str()
        ),
        "dirty": source.dirty,
    }))
}

const GITHUB_TOKEN: &str = "GH_TOKEN";

/// Parses and bounds the `GH_TOKEN` in `available`, if one is set.
pub(super) fn read_github_token(
    available: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<String>, NativeV2CliError> {
    available(GITHUB_TOKEN)
        .map(|value| {
            value
                .into_string()
                .map_err(|_| NativeV2CliError::GitHubToken)
                .and_then(validate_github_token)
        })
        .transpose()
}

/// Whether a command may send the invoking shell's `GH_TOKEN` to its controller.
///
/// Named targets resolve GitHub access from their own stored connection, so the shell token
/// reaches them only after an explicit `--forward-gh-token`. Clap guarantees the flag implies a
/// named target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GitHubTokenScope {
    /// The local controller, which reads `GH_TOKEN` itself.
    Local,
    /// A named target without the opt-in: `GH_TOKEN` is never sent.
    Withheld,
    /// A named target with `--forward-gh-token`: `GH_TOKEN` is sent and must be set.
    Forwarded,
}

impl GitHubTokenScope {
    pub(super) fn new(named_target: bool, forward: bool) -> Self {
        match (named_target, forward) {
            (false, _) => Self::Local,
            (true, false) => Self::Withheld,
            (true, true) => Self::Forwarded,
        }
    }

    /// The one environment every value sent to the controller is read from.
    pub(super) fn outbound<'a>(
        self,
        available: &'a dyn Fn(&str) -> Option<OsString>,
    ) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            if self == Self::Withheld && name == GITHUB_TOKEN {
                None
            } else {
                available(name)
            }
        }
    }

    /// The token sent in the request's GitHub.com token field; required once forwarded.
    pub(super) fn forwarded_token(
        self,
        available: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Option<String>, NativeV2CliError> {
        if self != Self::Forwarded {
            return Ok(None);
        }
        read_github_token(available)?.map(Some).ok_or_else(|| {
            NativeV2CliError::Usage("--forward-gh-token requires GH_TOKEN to be set".to_owned())
        })
    }
}

pub(super) fn validate_github_token(value: String) -> Result<String, NativeV2CliError> {
    if value.is_empty() || value.len() > 4_096 || value.contains('\0') {
        Err(NativeV2CliError::GitHubToken)
    } else {
        Ok(value)
    }
}

fn prepare_intent(
    run: &RunCommand,
    resolved: ResolvedRunProfile,
    initial_input: serde_json::Value,
    environment: Option<openengine_cluster_protocol::RuntimeEnvironment>,
) -> Result<TargetRunIntent, NativeV2CliError> {
    validate_workspace_options(run)?;
    if let Some(workspace) = &run.workspace {
        crate::native_v2_admission::validate_workspace_mode(
            Some(workspace),
            &resolved.graph,
            environment.as_ref(),
        )
        .map_err(NativeV2CliError::InvalidRun)?;
    }
    validate_graph_profile(&resolved.graph)?;
    crate::native_v2_files::inputs::validate_input(&resolved.graph.initial_input, &initial_input)
        .map_err(NativeV2CliError::InitialInput)?;
    let submission_key = run
        .submission_key
        .clone()
        .map_or_else(fresh_submission_key, Ok)?;
    Ok(TargetRunIntent {
        profile_name: resolved.profile_name,
        environment_name: None,
        title: run.title.clone(),
        graph: resolved.graph,
        initial_input,
        runtime: resolved.runtime,
        environment,
        workspace: run.workspace.clone(),
        branch: run.branch.clone(),
        submission_key,
    })
}

fn validate_workspace_options(run: &RunCommand) -> Result<(), NativeV2CliError> {
    let Some(workspace) = &run.workspace else {
        return Ok(());
    };
    workspace
        .validate()
        .map_err(|error| NativeV2CliError::Usage(error.into()))?;
    if run.repository.is_some()
        || run.branch.is_some()
        || run.revision.is_some()
        || run.source_connection.is_some()
        || run.source_forge.is_some()
        || run.worktree.is_some()
    {
        return Err(NativeV2CliError::Usage(
            "workspace mode rejects Git source, worktree and delivery flags".into(),
        ));
    }
    if run.target.is_some()
        && (workspace.is_in_place()
            || workspace.copy_root
            || run.cwd.is_some()
            || workspace.local_directory.is_some())
    {
        return Err(NativeV2CliError::Usage("named workspace targets require managed placement and target file seeds; --cwd and copyRoot are local only".into()));
    }
    Ok(())
}

fn read_run_environment(
    input: &Option<crate::native_v2_cli::RunEnvironmentInput>,
) -> Result<Option<openengine_cluster_protocol::RuntimeEnvironment>, NativeV2CliError> {
    match input {
        None | Some(crate::native_v2_cli::RunEnvironmentInput::Saved(_)) => Ok(None),
        Some(crate::native_v2_cli::RunEnvironmentInput::Empty) => Ok(Some(Default::default())),
        Some(crate::native_v2_cli::RunEnvironmentInput::File(path)) => {
            read_json("run environment", path).map(Some)
        }
    }
}

pub(super) fn select_connections<F>(
    runtime: &RuntimePlan,
    definition: Option<&openengine_cluster_protocol::RuntimeEnvironment>,
    available: F,
) -> Result<RunConnectionValues, NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
{
    select_connection_requirements(
        openengine_cluster_protocol::run_connection_requirements(runtime, definition)
            .into_iter()
            .map(|(key, fields)| (key, fields.into_iter().collect()))
            .collect(),
        available,
    )
}

pub(super) fn select_connection_requirements<F>(
    requirements: RunConnectionRequirements,
    available: F,
) -> Result<RunConnectionValues, NativeV2CliError>
where
    F: Fn(&str) -> Option<OsString>,
{
    let mut selected = BTreeMap::new();
    for (key, fields) in requirements {
        let mut values = BTreeMap::new();
        for name in fields {
            if name.as_str().eq_ignore_ascii_case("ZEROSHOT_API_KEY") {
                continue;
            }
            let Some(value) = available(name.as_str()) else {
                continue;
            };
            let value = value
                .into_string()
                .map_err(|_| NativeV2CliError::Environment(name.clone()))?;
            values.insert(name, value);
        }
        if !values.is_empty() {
            selected.insert(
                key,
                StaticConnectionValues::new(values)
                    .map_err(|error| NativeV2CliError::Usage(error.to_string()))?,
            );
        }
    }
    Ok(selected)
}

fn materialize_graph(selection: &RunGraph) -> Result<GraphSpec, NativeV2CliError> {
    match selection {
        RunGraph::File(path) => super::super::definition::read("graph", path),
        RunGraph::Parsed(graph) => Ok(graph.as_ref().clone()),
        RunGraph::Template {
            template, delivery, ..
        } => template.materialize(*delivery).map_err(template_error),
    }
}

fn materialize_runtime(
    selection: &RunGraph,
    graph: &GraphSpec,
    source: openengine_cluster_protocol::RunResumeRuntime,
) -> Result<RuntimePlan, NativeV2CliError> {
    let feedback = template_feedback(selection);
    let runtime = match source {
        openengine_cluster_protocol::RunResumeRuntime::Exact { runtime } => runtime,
        openengine_cluster_protocol::RunResumeRuntime::Uniform { runtime: uniform } => {
            let template = match selection {
                RunGraph::Template { template, .. } => Some(*template),
                _ => None,
            };
            return uniform.materialize(graph, feedback, template);
        }
    };
    apply_template_runtime(selection, runtime, feedback)
}

pub(super) fn read_runtime(
    source: &RunRuntime,
) -> Result<openengine_cluster_protocol::RunResumeRuntime, NativeV2CliError> {
    use openengine_cluster_protocol::RunResumeRuntime;
    use super::super::definition;
    match source {
        RunRuntime::Exact(path) => definition::read("runtime config", path)
            .map(|runtime| RunResumeRuntime::Exact { runtime }),
        RunRuntime::Uniform(path) => definition::read("uniform runtime config", path)
            .map(|runtime| RunResumeRuntime::Uniform { runtime }),
        RunRuntime::Parsed(runtime) => Ok(runtime.as_ref().clone()),
    }
}

fn template_feedback(selection: &RunGraph) -> crate::native_v2_contract::PullRequestFeedback {
    match selection {
        RunGraph::Template {
            ignore_pr_feedback: true,
            ..
        } => crate::native_v2_contract::PullRequestFeedback::Ignore,
        _ => crate::native_v2_contract::PullRequestFeedback::Consider,
    }
}

fn apply_template_runtime(
    selection: &RunGraph,
    mut runtime: RuntimePlan,
    feedback: crate::native_v2_contract::PullRequestFeedback,
) -> Result<RuntimePlan, NativeV2CliError> {
    let RunGraph::Template {
        template,
        delivery,
        ignore_pr_feedback,
    } = selection
    else {
        return Ok(runtime);
    };
    let Some((name, binding)) = template
        .delivery_runtime_binding_with_feedback(*delivery, feedback)
        .map_err(template_error)?
    else {
        return Ok(runtime);
    };
    insert_template_binding(&mut runtime, name, binding, *ignore_pr_feedback)?;
    Ok(runtime)
}

trait UniformRuntimeMaterialize {
    fn materialize(
        self,
        graph: &GraphSpec,
        feedback: crate::native_v2_contract::PullRequestFeedback,
        template: Option<BuiltinGraphTemplate>,
    ) -> Result<RuntimePlan, NativeV2CliError>;
}
impl UniformRuntimeMaterialize for UniformRuntimePlan {
    fn materialize(
        self,
        graph: &GraphSpec,
        pull_request_feedback: crate::native_v2_contract::PullRequestFeedback,
        template: Option<BuiltinGraphTemplate>,
    ) -> Result<RuntimePlan, NativeV2CliError> {
        let scope = self.session_scope;
        let mut runtime =
            crate::native_v2_runtime_config::expand_uniform(self, graph, pull_request_feedback);
        if scope.is_none()
            && let Some(template) = template
        {
            for (name, binding) in runtime.nodes_mut() {
                if let NodeRuntimeBinding::Agent { session_scope, .. } = binding {
                    *session_scope = template.default_session_scope(name.as_str());
                }
            }
        }
        Ok(runtime)
    }
}

fn insert_template_binding(
    runtime: &mut RuntimePlan,
    name: openengine_cluster_protocol::NodeName,
    binding: NodeRuntimeBinding,
    override_feedback: bool,
) -> Result<(), NativeV2CliError> {
    let nodes = runtime.nodes_mut();
    if let Some(existing) = nodes.get_mut(&name) {
        if matches!(binding, NodeRuntimeBinding::CommentDelivery { .. }) {
            return if matches!(existing, NodeRuntimeBinding::CommentDelivery { .. }) {
                Ok(())
            } else {
                Err(NativeV2CliError::Usage(format!(
                    "runtime config must bind template-owned node {:?} as comment_delivery",
                    name.as_str()
                )))
            };
        }
        let NodeRuntimeBinding::GitDelivery {
            pull_request_feedback,
            ..
        } = existing
        else {
            return Err(NativeV2CliError::Usage(format!(
                "runtime config must bind template-owned node {:?} as git_delivery",
                name.as_str()
            )));
        };
        if override_feedback {
            *pull_request_feedback = crate::native_v2_contract::PullRequestFeedback::Ignore;
        }
        return Ok(());
    }
    nodes.insert(name, binding);
    Ok(())
}

fn template_error(error: impl std::fmt::Display) -> NativeV2CliError {
    NativeV2CliError::Usage(error.to_string())
}

fn validate_graph_profile(graph: &GraphSpec) -> Result<(), NativeV2CliError> {
    if graph.profile == GraphProfile::Full {
        return Ok(());
    }
    Err(NativeV2CliError::Usage(
        "Zeroshot requires graph profile openengine.graph.full/v1".to_owned(),
    ))
}

pub(super) fn read_json<T>(kind: &'static str, path: &Path) -> Result<T, NativeV2CliError>
where
    T: serde::de::DeserializeOwned,
{
    let bytes = std::fs::read(path).map_err(|source| NativeV2CliError::Read {
        kind,
        path: path.to_owned(),
        source,
    })?;
    openengine_cluster_protocol::bounded_json_from_slice(&bytes).map_err(|source| {
        NativeV2CliError::Json {
            kind,
            path: path.to_owned(),
            source,
        }
    })
}

fn needs_runtime_discovery(runtime: &openengine_cluster_protocol::RuntimePlan) -> bool {
    runtime.has_scripts() || runtime.global_agents().postmortem.runtime.is_some()
}

fn fresh_submission_key() -> Result<IdempotencyKey, NativeV2CliError> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|_| NativeV2CliError::Randomness)?;
    let mut key = String::from("cli-");
    for byte in random {
        use fmt::Write as _;
        let _ = write!(&mut key, "{byte:02x}");
    }
    IdempotencyKey::new(key).map_err(|error| NativeV2CliError::Usage(error.to_owned()))
}

#[cfg(test)]
#[path = "submission/tests.rs"]
mod tests;
