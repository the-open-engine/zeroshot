use std::ffi::OsString;
use std::path::PathBuf;

use clap::Parser;
use openengine_cluster_protocol::{
    CheckpointId, RunResumeFrom, ConnectionKey, ConnectionScope, Cursor, EnvironmentVariableName,
    ExecutionRef, IdempotencyKey, RunTitle, SourceBranchId, SourceRepositoryId, SourceRevisionId,
};

use super::{
    RunExportWorkspaceArgs, AcpArgs, AttachArgs, Cli, CliCommand, ConnectionCommand,
    ConnectionScopeArg, StackCommand, StackSelectorArgs, StackSubmitArgs, RunArgs,
    RunCheckpointsArgs, RunResumeArgs, RunLogsArgs, RunHistoryArgs, RunSelectorArgs, RunWatchArgs,
    TargetCommand, TemplateCommand, TemplateName, UtilityCommand,
};
use crate::native_v2_cli::{
    BuiltinGraphTemplate, ConnectionInput, ConnectionRoute, ConnectionSetCommand, StackSelector,
    StackSubmitCommand, NativeV2CliCommand, NativeV2CliError, ProfileQualifier, ProfileReference,
    RunCommand, RunGraph, RunLogsCommand, RunHistoryCommand, RunRepository, RunSourceForge,
    RunRuntime, RunSelection, RunSelector, RunResumeCommand, RunCheckpointsCommand,
    RunWatchCommand, ReverseTargetConfig, TargetAdd, TargetServe, TemplateDelivery,
};

#[path = "convert/profile_commands.rs"]
mod profile_commands;
use profile_commands::profile_name;

/// Parse public command-line arguments after the executable name.
///
/// Help and version requests are returned as static commands so callers can select their output
/// stream without letting Clap terminate the process. Unknown options are rejected by the same
/// typed schema that generates help and documentation.
pub fn parse_native_v2_args<I>(args: I) -> Result<NativeV2CliCommand, NativeV2CliError>
where
    I: IntoIterator<Item = OsString>,
{
    let arguments = std::iter::once(OsString::from("zeroshot")).chain(args);
    match Cli::try_parse_from(arguments) {
        Ok(cli) => cli.into_command(),
        Err(error) => match error.kind() {
            clap::error::ErrorKind::DisplayHelp
            | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
                Ok(NativeV2CliCommand::Help(error.to_string()))
            }
            clap::error::ErrorKind::DisplayVersion => Ok(NativeV2CliCommand::Version),
            _ => Err(usage(error.to_string().trim_end())),
        },
    }
}

impl Cli {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let _contract = self.api_contract;
        if self.version {
            return Ok(NativeV2CliCommand::Version);
        }
        self.command
            .ok_or_else(|| usage("a command is required"))?
            .into_command()
    }
}

impl CliCommand {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::Effect { command } => Ok(NativeV2CliCommand::Effect(command)),
            Self::Memory { mut command } => {
                if let super::super::MemoryCommand::List { target, .. } = &mut command {
                    *target = validated_target(target.take())?;
                }
                Ok(NativeV2CliCommand::Memory(command))
            }
            Self::Schema { command } => Ok(NativeV2CliCommand::Schema(command)),
            Self::Interface(command) => command.into_command(),
            Self::Target { command } => command.into_command(),
            command => command.into_execution_command(),
        }
    }

    fn into_execution_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::Cleanup { target, all } => Ok(NativeV2CliCommand::File(
                crate::native_v2_cli::FileCommand {
                    target: validated_target(target)?,
                    request: openengine_cluster_protocol::FileRequest::Cleanup { all },
                    transfer: crate::native_v2_cli::FileCommandTransfer::None,
                },
            )),
            Self::File { command } => command.into_command(),
            Self::Runner { command } => Ok(NativeV2CliCommand::Runner(command)),
            Self::Environment { command } => Ok(NativeV2CliCommand::Environment(command)),
            Self::Delegation { command } => command.into_command(),
            Self::Connection { command } => command.into_command(),
            Self::Profile { command } => command.into_command(),
            Self::Template { command } => command.into_command(),
            Self::Stack { command } => command.into_command(),
            Self::Run(args) => args.into_command(),
            Self::Utility(command) => command.into_command(),
            _ => Err(usage("expected an execution or management command")),
        }
    }
}

impl super::InterfaceCommand {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::Acp(args) => args.into_command(),
            Self::World {
                action: Some(super::WorldAction::Render(args)),
                ..
            } => Ok(NativeV2CliCommand::WorldRender(*args)),
            Self::World {
                action: None,
                path,
                all,
                include_agents,
                no_open,
                port,
                factory_feeds,
                agent_feeds,
                target,
            } => {
                let target = validated_target(target)?;
                let resolved_path = if all {
                    None
                } else if path.is_some() {
                    path
                } else if target.is_some() {
                    None
                } else {
                    Some(PathBuf::from("."))
                };
                Ok(NativeV2CliCommand::World {
                    path: resolved_path,
                    all,
                    include_agents,
                    no_open,
                    port,
                    factory_feeds,
                    agent_feeds,
                    target,
                })
            }
            Self::Ui { listen, target } => ui_command(listen, target),
        }
    }
}

fn ui_command(
    listen: std::net::SocketAddr,
    target: Option<String>,
) -> Result<NativeV2CliCommand, NativeV2CliError> {
    Ok(NativeV2CliCommand::Ui {
        listen,
        target: validated_target(target)?,
    })
}

impl AcpArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let name = self
            .profile
            .strip_prefix("local:")
            .ok_or_else(|| usage("ACP requires --profile local:NAME"))?;
        Ok(NativeV2CliCommand::Acp {
            profile: profile_name(name.to_owned())?,
        })
    }
}

impl ConnectionCommand {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::List(args) => Ok(NativeV2CliCommand::ConnectionList(connection_route(
                args.target,
                args.scope,
            )?)),
            Self::Set(args) => connection_set_command(args),
            Self::Delete(args) => Ok(NativeV2CliCommand::ConnectionDelete {
                route: connection_route(args.route.target, args.route.scope)?,
                key: ConnectionKey::new(args.key)
                    .map_err(|error| usage(format!("invalid connection key: {error}")))?,
            }),
        }
    }
}

fn connection_set_command(
    args: super::ConnectionSetArgs,
) -> Result<NativeV2CliCommand, NativeV2CliError> {
    let key = ConnectionKey::new(args.key)
        .map_err(|error| usage(format!("invalid connection key: {error}")))?;
    let input = if args.json_stdin {
        ConnectionInput::JsonStdin
    } else {
        ConnectionInput::Prompt(connection_fields(args.field)?)
    };
    Ok(NativeV2CliCommand::ConnectionSet(ConnectionSetCommand {
        route: connection_route(args.route.target, args.route.scope)?,
        key,
        input,
    }))
}

fn connection_fields(
    fields: Vec<String>,
) -> Result<Vec<EnvironmentVariableName>, NativeV2CliError> {
    let fields = fields
        .into_iter()
        .map(EnvironmentVariableName::new)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| usage(format!("invalid connection field: {error}")))?;
    if fields
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        != fields.len()
    {
        return Err(usage("connection fields must be unique"));
    }
    Ok(fields)
}

fn connection_route(
    target: Option<String>,
    scope: Option<ConnectionScopeArg>,
) -> Result<ConnectionRoute, NativeV2CliError> {
    Ok(ConnectionRoute {
        target: validated_target(target)?,
        scope: scope.map(|scope| match scope {
            ConnectionScopeArg::User => ConnectionScope::User,
            ConnectionScopeArg::Org => ConnectionScope::Org,
        }),
    })
}

impl UtilityCommand {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::Update => Ok(NativeV2CliCommand::Update),
            Self::List(args) => args.into_command(),
            Self::Status(args) => args.into_selector().map(NativeV2CliCommand::Status),
            Self::History(args) => args.into_command(),
            Self::Watch(args) => args.into_command(),
            Self::Logs(args) => args.into_command(),
            Self::Attach(args) => args.into_command(),
            Self::ForceStop(args) => args.into_selector().map(NativeV2CliCommand::ForceStop),
            Self::Suspend(args) => args.into_selector().map(NativeV2CliCommand::Suspend),
            Self::Steer(args) => args.into_command(),
            Self::Answer(args) => Ok(NativeV2CliCommand::Answer {
                request_id: args
                    .request_id
                    .map(openengine_cluster_protocol::VectorId::new)
                    .transpose()
                    .map_err(|error| usage(error.to_string()))?,
                run: args.run.into_selector()?,
                input: args.input,
                forward_github_token: args.forward_github_token,
            }),
            Self::Inbox(args) => match args.command {
                super::InboxCommand::Show { run, request_id } => Ok(NativeV2CliCommand::InboxShow(
                    run.into_selector()?,
                    request_id
                        .map(openengine_cluster_protocol::VectorId::new)
                        .transpose()
                        .map_err(|e| usage(e.to_string()))?,
                )),
                super::InboxCommand::List {
                    route,
                    after,
                    limit,
                } => Ok(NativeV2CliCommand::InboxList {
                    target: validated_target(route.target)?,
                    params: openengine_cluster_protocol::InboxListParams {
                        after: after.map(openengine_cluster_protocol::RunId::new),
                        limit,
                    },
                }),
            },
            Self::Vectors(args) => {
                if let Some(super::RunVectorCommand::Show { run, id }) = args.command {
                    return Ok(NativeV2CliCommand::Vector {
                        run: run.into_selector()?,
                        id: openengine_cluster_protocol::VectorId::new(id)
                            .map_err(|error| usage(error.to_string()))?,
                    });
                }
                let run = RunSelectorArgs {
                    part: args.part,
                    run_id: args.run_id.ok_or_else(|| usage("a run ID is required"))?,
                    target: args.target,
                }
                .into_selector()?;
                Ok(NativeV2CliCommand::Vectors(
                    crate::native_v2_cli::RunVectorsCommand {
                        run,
                        after: args
                            .after
                            .map(openengine_cluster_protocol::VectorId::new)
                            .transpose()
                            .map_err(|error| usage(error.to_string()))?,
                        limit: args.limit,
                    },
                ))
            }
            recovery @ (Self::Resume(_) | Self::Checkpoints(_) | Self::DiscardWorkspace(_)) => {
                recovery.into_recovery_command()
            }
            Self::ExportWorkspace(args) => args.into_command(),
            Self::Version => Ok(NativeV2CliCommand::Version),
        }
    }

    fn into_recovery_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::Resume(args) => args.into_command(),
            Self::Checkpoints(args) => args.into_command(),
            Self::DiscardWorkspace(args) => args
                .into_selector()
                .map(NativeV2CliCommand::DiscardWorkspace),
            _ => unreachable!("recovery command was checked by the caller"),
        }
    }
}

impl super::RunListArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let params = openengine_cluster_protocol::HostedRunListPageParams {
            limit: self.limit,
            cursor: self.cursor,
        };
        params.validate().map_err(usage)?;
        Ok(NativeV2CliCommand::List {
            target: validated_target(self.route.target)?,
            params,
        })
    }
}

impl super::RunSteerArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let text = match (self.text, self.text_file, self.text_stdin) {
            (Some(text), None, false) => crate::native_v2_cli::SteerText::Text(text),
            (None, Some(path), false) => crate::native_v2_cli::SteerText::File(path),
            (None, None, true) => crate::native_v2_cli::SteerText::Stdin,
            _ => {
                return Err(NativeV2CliError::Usage(
                    "steer requires exactly one text source".into(),
                ));
            }
        };
        let networks = self
            .networks
            .into_iter()
            .map(openengine_cluster_protocol::NodeName::new)
            .collect::<Result<std::collections::BTreeSet<_>, _>>()
            .map_err(|error| NativeV2CliError::Usage(error.to_string()))?
            .into_iter()
            .collect::<Vec<_>>();
        let run = self.run.into_selector()?;
        if !networks.is_empty() && run.target.is_some() {
            return Err(NativeV2CliError::Usage(
                "network messages use the node's current run; --target is unsupported".into(),
            ));
        }
        let mode = steer_mode(self.mode.as_deref(), !networks.is_empty());
        let node = self
            .node
            .map(openengine_cluster_protocol::NodeName::new)
            .transpose()
            .map_err(|error| NativeV2CliError::Usage(error.to_string()))?;
        Ok(NativeV2CliCommand::Steer {
            run,
            text,
            node,
            networks,
            mode,
        })
    }
}

fn steer_mode(requested: Option<&str>, network: bool) -> openengine_cluster_protocol::SteeringMode {
    match requested {
        Some("once") => openengine_cluster_protocol::SteeringMode::Once,
        Some("standing") => openengine_cluster_protocol::SteeringMode::Standing,
        _ if network => openengine_cluster_protocol::SteeringMode::Once,
        _ => openengine_cluster_protocol::SteeringMode::Standing,
    }
}

impl RunResumeArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        if self.due {
            return Ok(NativeV2CliCommand::ResumeDue {
                target: validated_target(self.target)?,
                controller: self.controller.controller.unwrap_or_default(),
                forward_github_token: self.forward_gh_token,
            });
        }
        let from = self
            .from_checkpoint
            .map(CheckpointId::new)
            .transpose()
            .map_err(|error| usage(format!("invalid --from-checkpoint: {error}")))?
            .map(|checkpoint_id| RunResumeFrom::Checkpoint { checkpoint_id })
            .or_else(|| self.restart.then_some(RunResumeFrom::Restart {}));
        let runtime = if self.runtime_config.is_some() || self.uniform_runtime_config.is_some() {
            Some(run_runtime(
                self.runtime_config,
                self.uniform_runtime_config,
            )?)
        } else {
            None
        };
        Ok(NativeV2CliCommand::Resume(RunResumeCommand {
            api_observed_part: self
                .api_observed_part
                .map(openengine_cluster_protocol::RunId::new),
            api_require_operation_key: self.api_require_operation_key,
            operation_key: self
                .operation_key
                .map(openengine_cluster_protocol::RecoveryOperationKey::new)
                .transpose()
                .map_err(|error| usage(format!("invalid --operation-key: {error}")))?,
            runtime,
            run: super::LocalLaunchArgs {
                run: RunSelectorArgs {
                    run_id: self
                        .run_id
                        .ok_or_else(|| usage("resume requires RUN_ID or --due"))?,
                    part: self.part,
                    target: self.target,
                },
                controller: self.controller,
            }
            .into_selector()?,
            from,
            discard_workspace_changes: self.discard_workspace_changes,
            forward_github_token: self.forward_gh_token,
        }))
    }
}

impl RunExportWorkspaceArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let run = RunSelectorArgs {
            part: None,
            run_id: self.run_id,
            target: Some(self.target),
        }
        .into_selector()?;
        let from_checkpoint = self
            .from_checkpoint
            .map(CheckpointId::new)
            .transpose()
            .map_err(|error| usage(format!("invalid --from-checkpoint: {error}")))?;
        if self.output.as_os_str().is_empty() {
            return Err(usage("--output must be a nonempty path"));
        }
        Ok(NativeV2CliCommand::ExportWorkspace(
            crate::native_v2_cli::RunExportWorkspaceCommand {
                target: run.target.ok_or_else(|| usage("--target is required"))?,
                params: openengine_cluster_protocol::RunExportWorkspaceParams {
                    run_id: run.run_id,
                    from_checkpoint,
                },
                output: self.output,
            },
        ))
    }
}

impl RunCheckpointsArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let after = self
            .after
            .map(CheckpointId::new)
            .transpose()
            .map_err(|error| usage(format!("invalid --after: {error}")))?;
        Ok(NativeV2CliCommand::Checkpoints(RunCheckpointsCommand {
            run: self.run.into_selector()?,
            after,
            limit: self.limit,
        }))
    }
}

impl TargetCommand {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::List(args) => Ok(NativeV2CliCommand::TargetList { json: args.json }),
            Self::Remove(args) => {
                validate_public_id(&args.name, "target name")?;
                Ok(NativeV2CliCommand::TargetRemove {
                    name: args.name,
                    json: args.json,
                })
            }
            Self::Queue(command) => Ok(NativeV2CliCommand::TargetQueue(command)),
            Self::Add(args) => {
                validate_public_id(&args.name, "target name")?;
                Ok(NativeV2CliCommand::TargetAdd(TargetAdd {
                    allow_offline: args.allow_offline,
                    name: args.name,
                    url: args.url,
                    direct: args.direct,
                }))
            }
            Self::Login(args) => {
                validate_public_id(&args.name, "target name")?;
                Ok(NativeV2CliCommand::TargetLogin { name: args.name })
            }
            Self::Sizes(args) => {
                validate_public_id(&args.name, "target name")?;
                Ok(NativeV2CliCommand::TargetSizes {
                    name: args.name,
                    json: args.json,
                })
            }
            Self::Serve(args) => {
                let args = *args;
                args.policy.check_labels()?;
                let storage = match (args.storage, args.registration) {
                    (Some(path), _) => path,
                    (None, Some(id)) => crate::native_v2_cli::default_local_state_root()?
                        .join("runners")
                        .join(id.to_string()),
                    (None, None) => return Err(usage("provide --registration or --storage")),
                };
                Ok(NativeV2CliCommand::TargetServe(TargetServe {
                    listen: args.listen.unwrap_or(([127, 0, 0, 1], 0).into()),
                    public_origin: args.public_origin.unwrap_or_default(),
                    reverse: args.connect.map(|origin| ReverseTargetConfig {
                        policy: args.policy,
                        origin,
                        registration: args.registration,
                        enrollment_code: args.enrollment_code,
                        enrollment_file: args.enrollment_file,
                        contained: args.contained,
                        rotate: args.rotate,
                    }),
                    storage,
                    operator_diagnostics_json: args.operator_diagnostics_json,
                    bootstrap_key_file: args.bootstrap_key_file,
                }))
            }
        }
    }
}

impl TemplateCommand {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::List => Ok(NativeV2CliCommand::TemplateList),
            Self::Show(args) => {
                let template = args.template.into_template()?;
                Ok(NativeV2CliCommand::TemplateShow {
                    template,
                    delivery: template_delivery(template, args.delivery.selection())?,
                    json: args.json,
                })
            }
        }
    }
}

impl StackCommand {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        match self {
            Self::Validate(args) => Ok(NativeV2CliCommand::StackValidate { file: args.file }),
            Self::Submit(args) => args.into_command(),
            Self::Status(args) => stack_selector(args).map(NativeV2CliCommand::StackStatus),
            Self::Watch(args) => stack_selector(args).map(NativeV2CliCommand::StackWatch),
            Self::ForceStop(args) => stack_selector(args).map(NativeV2CliCommand::StackForceStop),
        }
    }
}

impl StackSubmitArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let target = required_target(self.target)?;
        let submission_key = IdempotencyKey::new(self.submission_key)
            .map_err(|error| usage(format!("invalid --submission-key: {error}")))?;
        Ok(NativeV2CliCommand::StackSubmit(StackSubmitCommand {
            target,
            file: self.file,
            detach: self.detach,
            submission_key,
            forward_github_token: self.forward_gh_token,
        }))
    }
}

fn stack_selector(args: StackSelectorArgs) -> Result<StackSelector, NativeV2CliError> {
    validate_public_id(&args.stack_id, "stack ID")?;
    Ok(StackSelector {
        target: required_target(args.target)?,
        stack_id: openengine_cluster_protocol::StackId::new(args.stack_id),
    })
}

impl TemplateName {
    fn into_template(self) -> Result<BuiltinGraphTemplate, NativeV2CliError> {
        let name = clap::ValueEnum::to_possible_value(&self)
            .ok_or_else(|| usage("Clap template value has no name"))?;
        BuiltinGraphTemplate::parse(name.get_name())
            .ok_or_else(|| usage("Clap template value is outside the built-in catalog"))
    }
}

impl RunArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let route = run_route(self.target, self.repository, self.branch, self.revision)?;
        let source_forge = source_forge(
            self.source_provider,
            self.source_base_url,
            route.repository.as_ref(),
        )?;
        let selection = run_selection(RunSelectionArgs {
            profile: self.profile,
            graph: self.graph,
            template: self.template,
            exact: self.runtime_config,
            uniform: self.uniform_runtime_config,
            delivery: self.delivery.selection(),
        })?;
        let mut bind_environment = std::collections::BTreeMap::new();
        for value in self.bind_environment {
            let (name, file) = value
                .split_once('=')
                .filter(|(_, file)| !file.is_empty())
                .ok_or_else(|| usage("--bind-environment requires NAME=FILE"))?;
            let alias = openengine_cluster_protocol::RunProfileName::new(name)
                .map_err(|error| usage(format!("invalid --bind-environment alias: {error}")))?;
            if bind_environment.insert(alias, file.into()).is_some() {
                return Err(usage(format!("duplicate --bind-environment alias {name}")));
            }
        }
        Ok(NativeV2CliCommand::Run(Box::new(RunCommand {
            bind_environment,
            requests: self
                .requests
                .map(|_| openengine_cluster_protocol::RunRequests::Invoker),
            controller: self.controller.controller.unwrap_or_default(),
            target: route.target.clone(),
            workspace: if self.workspace {
                use openengine_cluster_protocol::{RunWorkspace, WorkspacePlacement};
                let placement = match self.workspace_placement.as_deref() {
                    Some("in-place") => WorkspacePlacement::InPlace,
                    Some("managed") => WorkspacePlacement::Managed,
                    _ if route.target.is_some()
                        || self.copy_workspace
                        || !self.workspace_seed.is_empty() =>
                    {
                        WorkspacePlacement::Managed
                    }
                    _ => WorkspacePlacement::InPlace,
                };
                let workspace = RunWorkspace {
                    placement,
                    local_directory: None,
                    seeds: self
                        .workspace_seed
                        .into_iter()
                        .map(super::files::workspace_seed)
                        .collect::<Result<_, _>>()?,
                    copy_root: self.copy_workspace,
                };
                workspace.validate().map_err(usage)?;
                Some(workspace)
            } else {
                None
            },
            cwd: self.cwd,
            worktree: self.worktree.then_some(
                self.worktree_base
                    .unwrap_or(super::super::LocalWorktreeBase::Local),
            ),
            source_connection: self
                .source_connection
                .map(openengine_cluster_protocol::ConnectionKey::new)
                .transpose()
                .map_err(|error| usage(format!("invalid --source-connection: {error}")))?,
            source_forge,
            title: RunTitle::new(self.title)
                .map_err(|error| usage(format!("invalid --title: {error}")))?,
            input: run_input(self.input, self.task_from, self.task_connection)?,
            environment: if let Some(value) = self.environment_ref {
                Some(crate::native_v2_cli::RunEnvironmentInput::Saved(value))
            } else if self.no_environment {
                Some(crate::native_v2_cli::RunEnvironmentInput::Empty)
            } else {
                self.environment
                    .map(crate::native_v2_cli::RunEnvironmentInput::File)
            },
            selection,
            repository: route.repository,
            branch: route.branch,
            revision: route.revision,
            detach: self.detach,
            validate_only: self.validate_only,
            submission_key: submission_key(self.submission_key)?,
            forward_github_token: self.forward_gh_token,
        })))
    }
}

fn source_forge(
    provider: Option<String>,
    base_url: Option<String>,
    repository: Option<&RunRepository>,
) -> Result<Option<RunSourceForge>, NativeV2CliError> {
    match (provider, base_url) {
        (None, None) => Ok(None),
        (Some(_), Some(_)) if matches!(repository, Some(RunRepository::GitHub(_))) => Err(usage(
            "explicit source instances require a Git remote URL instead of GitHub owner/name shorthand",
        )),
        (Some(provider), Some(base_url)) => Ok(Some(RunSourceForge {
            provider: openengine_cluster_protocol::SourceForgeProviderId::new(provider)
                .map_err(|error| usage(format!("invalid --source-provider: {error}")))?,
            base_url: openengine_cluster_protocol::SourceForgeBaseUrl::new(base_url)
                .map_err(|error| usage(format!("invalid --source-base-url: {error}")))?,
        })),
        _ => Err(usage(
            "--source-provider and --source-base-url must be supplied together",
        )),
    }
}

fn run_input(
    file: Option<PathBuf>,
    url: Option<String>,
    connection: Option<String>,
) -> Result<crate::native_v2_cli::RunInput, NativeV2CliError> {
    use crate::native_v2_cli::RunInput;
    if let Some(url) = url {
        let connection = connection
            .map(openengine_cluster_protocol::ConnectionKey::new)
            .transpose()
            .map_err(|e| usage(format!("invalid --task-connection: {e}")))?;
        return Ok(RunInput::TaskFrom {
            url: task_url(&url)?,
            input: file,
            connection,
        });
    }
    file.map(RunInput::File)
        .ok_or_else(|| usage("--input or --task-from is required"))
}

fn task_url(url: &str) -> Result<String, NativeV2CliError> {
    crate::native_v2_review::resource::resource_url(url)
        .map(|(url, _)| url)
        .map_err(usage)
}

struct RunSelectionArgs<'a> {
    profile: Option<String>,
    graph: Option<PathBuf>,
    template: Option<TemplateName>,
    exact: Option<PathBuf>,
    uniform: Option<PathBuf>,
    delivery: (Option<&'a str>, bool, bool, bool, bool),
}

fn run_selection(args: RunSelectionArgs<'_>) -> Result<RunSelection, NativeV2CliError> {
    if args.profile.is_some() {
        return profile_run_selection(args);
    }
    inline_or_default_selection(args)
}

fn profile_run_selection(args: RunSelectionArgs<'_>) -> Result<RunSelection, NativeV2CliError> {
    let (has_graph, has_runtime, has_delivery) = selection_shape(&args);
    if has_graph | has_runtime | has_delivery {
        return Err(usage(
            "--profile cannot be combined with graph, runtime, or delivery options",
        ));
    }
    let profile = args
        .profile
        .ok_or_else(|| usage("profile selector is unavailable"))?;
    Ok(RunSelection::Profile(Some(parse_profile_reference(
        profile,
    )?)))
}

fn inline_or_default_selection(
    args: RunSelectionArgs<'_>,
) -> Result<RunSelection, NativeV2CliError> {
    let (has_graph, has_runtime, has_delivery) = selection_shape(&args);
    if !(has_graph | has_runtime | has_delivery) {
        return Ok(RunSelection::Profile(None));
    }
    if !has_graph | !has_runtime {
        return Err(usage(
            "inline runs require one graph/template and one runtime configuration",
        ));
    }
    Ok(RunSelection::Inline {
        graph: run_graph(args.graph, args.template, args.delivery)?,
        runtime: run_runtime(args.exact, args.uniform)?,
    })
}

fn selection_shape(args: &RunSelectionArgs<'_>) -> (bool, bool, bool) {
    (
        args.graph.is_some() | args.template.is_some(),
        args.exact.is_some() | args.uniform.is_some(),
        args.delivery.0.is_some()
            | args.delivery.1
            | args.delivery.2
            | args.delivery.3
            | args.delivery.4,
    )
}

fn parse_profile_reference(value: String) -> Result<ProfileReference, NativeV2CliError> {
    let (qualifier, name) = match value.split_once(':') {
        Some(("local", name)) => (Some(ProfileQualifier::Local), name),
        Some(("user", name)) => (Some(ProfileQualifier::User), name),
        Some(("org", name)) => (Some(ProfileQualifier::Org), name),
        Some(_) => return Err(usage("profile scope must be local, user, or org")),
        None => (None, value.as_str()),
    };
    Ok(ProfileReference {
        qualifier,
        name: profile_name(name.to_owned())?,
    })
}

fn run_runtime(
    exact: Option<PathBuf>,
    uniform: Option<PathBuf>,
) -> Result<RunRuntime, NativeV2CliError> {
    match (exact, uniform) {
        (Some(path), None) => Ok(RunRuntime::Exact(path)),
        (None, Some(path)) => Ok(RunRuntime::Uniform(path)),
        _ => Err(usage(
            "exactly one of --runtime-config or --uniform-runtime-config is required",
        )),
    }
}

struct ParsedRunRoute {
    target: Option<String>,
    repository: Option<RunRepository>,
    branch: Option<SourceBranchId>,
    revision: Option<SourceRevisionId>,
}

fn run_route(
    target: Option<String>,
    repository: Option<String>,
    branch: Option<String>,
    revision: Option<String>,
) -> Result<ParsedRunRoute, NativeV2CliError> {
    let target = validated_target(target)?;
    if target.is_none() && (repository.is_some() || branch.is_some() || revision.is_some()) {
        return Err(usage(
            "--repository, --branch, and --revision require --target",
        ));
    }
    let repository = repository.map(parse_repository).transpose()?;
    let branch = optional_branch(branch)?;
    let revision = revision
        .map(SourceRevisionId::new)
        .transpose()
        .map_err(|error| usage(format!("invalid --revision: {error}")))?;
    Ok(ParsedRunRoute {
        target,
        repository,
        branch,
        revision,
    })
}

fn parse_repository(value: String) -> Result<RunRepository, NativeV2CliError> {
    if let Ok(remote) = crate::source_code_provider::adapters::core::instance::git_remote(&value) {
        return Ok(RunRepository::Git(remote));
    }
    let github = crate::source_code_provider::adapters::core::github_repository_reference(
        &format!("https://github.com/{value}.git"),
    )
    .as_deref()
        == Some(value.as_str());
    if !github {
        return Err(usage(
            "--repository must be GitHub owner/name or a credential-free HTTPS/SSH Git URL",
        ));
    }
    SourceRepositoryId::new(value)
        .map(RunRepository::GitHub)
        .map_err(|error| usage(format!("invalid --repository: {error}")))
}

fn run_graph(
    graph: Option<PathBuf>,
    template: Option<TemplateName>,
    delivery: (Option<&str>, bool, bool, bool, bool),
) -> Result<RunGraph, NativeV2CliError> {
    let (delivery, push, pr, ship, no_pr_feedback) = delivery;
    match (graph, template) {
        (Some(path), None)
            if delivery_options_empty((delivery, push, pr, ship, no_pr_feedback)) =>
        {
            Ok(RunGraph::File(path))
        }
        (Some(_), None) => Err(usage(
            "delivery flags require --template; author delivery in custom graphs",
        )),
        (None, Some(template)) => {
            let template = template.into_template()?;
            let delivery = template_delivery(template, (delivery, push, pr, ship, no_pr_feedback))?;
            Ok(RunGraph::Template {
                template,
                delivery,
                ignore_pr_feedback: no_pr_feedback,
            })
        }
        _ => Err(usage("exactly one of --graph or --template is required")),
    }
}

fn delivery_options_empty(
    (delivery, push, pr, ship, no_pr_feedback): (Option<&str>, bool, bool, bool, bool),
) -> bool {
    delivery.is_none() && !(push || pr || ship || no_pr_feedback)
}

fn submission_key(
    submission_key: Option<String>,
) -> Result<Option<IdempotencyKey>, NativeV2CliError> {
    submission_key
        .map(IdempotencyKey::new)
        .transpose()
        .map_err(|error| usage(format!("invalid --submission-key: {error}")))
}

impl RunSelectorArgs {
    fn into_selector(self) -> Result<RunSelector, NativeV2CliError> {
        validate_public_id(&self.run_id, "run ID")?;
        if let Some(part) = &self.part {
            validate_public_id(part, "part ID")?;
        }
        Ok(RunSelector {
            part_id: self.part.map(openengine_cluster_protocol::RunId::new),
            controller: Default::default(),
            target: validated_target(self.target)?,
            run_id: openengine_cluster_protocol::RunId::new(self.run_id),
        })
    }
}

impl super::LocalLaunchArgs {
    fn into_selector(self) -> Result<RunSelector, NativeV2CliError> {
        let mut run = self.run.into_selector()?;
        run.controller = self.controller.controller.unwrap_or_default();
        Ok(run)
    }
}

impl RunWatchArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        Ok(NativeV2CliCommand::Watch(RunWatchCommand {
            follow: self.follow,
            run: self.run.into_selector()?,
            after: self.after.map(Cursor::new),
        }))
    }
}

impl RunHistoryArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        Ok(NativeV2CliCommand::History(RunHistoryCommand {
            run: self.run.into_selector()?,
            after: self.after.map(Cursor::new),
            definition: self.definition,
        }))
    }
}

impl RunLogsArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        let execution = self
            .execution
            .map(ExecutionRef::new)
            .transpose()
            .map_err(|error| usage(format!("invalid execution reference: {error}")))?;
        Ok(NativeV2CliCommand::Logs(RunLogsCommand {
            no_follow: self.no_follow,
            tail: self.tail,
            run: self.run.into_selector()?,
            after: self.after.map(Cursor::new),
            execution,
        }))
    }
}

impl AttachArgs {
    fn into_command(self) -> Result<NativeV2CliCommand, NativeV2CliError> {
        validate_public_id(&self.run_id, "run ID")?;
        let execution = ExecutionRef::new(self.execution)
            .map_err(|error| usage(format!("invalid execution reference: {error}")))?;
        Ok(NativeV2CliCommand::Attach {
            run: RunSelectorArgs {
                run_id: self.run_id,
                part: self.part,
                target: self.target,
            }
            .into_selector()?,
            execution,
        })
    }
}

fn template_delivery(
    template: BuiltinGraphTemplate,
    (selected, push, pr, ship, no_pr_feedback): (Option<&str>, bool, bool, bool, bool),
) -> Result<TemplateDelivery, NativeV2CliError> {
    let delivery = if selected.is_none() && !(push || pr || ship) {
        template.default_delivery()
    } else {
        selected_delivery(selected, push, pr, ship)?
    };
    validate_template_delivery(template, delivery, no_pr_feedback)?;
    Ok(delivery)
}

fn selected_delivery(
    selected: Option<&str>,
    push: bool,
    pr: bool,
    ship: bool,
) -> Result<TemplateDelivery, NativeV2CliError> {
    if selected.is_some() && (push || pr || ship) {
        return Err(exclusive_delivery_error());
    }
    match selected {
        Some(mode) => named_delivery(mode),
        None => flagged_delivery(push, pr, ship),
    }
}

fn validate_template_delivery(
    template: BuiltinGraphTemplate,
    delivery: TemplateDelivery,
    no_pr_feedback: bool,
) -> Result<(), NativeV2CliError> {
    if no_pr_feedback && !delivery_supports_feedback(delivery) {
        return Err(usage(
            "--no-pr-feedback requires pull-request or merge delivery",
        ));
    }
    if template.validate_delivery(delivery).is_err() {
        return Err(usage(format!(
            "delivery mode {} is not supported by --template {}",
            delivery,
            template.name()
        )));
    }
    Ok(())
}

fn named_delivery(mode: &str) -> Result<TemplateDelivery, NativeV2CliError> {
    match mode {
        "none" => Ok(TemplateDelivery::None),
        "push" => Ok(TemplateDelivery::Push),
        "pull_request" => Ok(TemplateDelivery::PullRequest),
        "merge" => Ok(TemplateDelivery::Merge),
        "comment" => Ok(TemplateDelivery::Comment),
        _ => Err(usage(format!("unknown template delivery mode {mode:?}"))),
    }
}

fn flagged_delivery(
    push: bool,
    pr: bool,
    ship: bool,
) -> Result<TemplateDelivery, NativeV2CliError> {
    match (push, pr, ship) {
        (false, false, false) => Ok(TemplateDelivery::None),
        (true, false, false) => Ok(TemplateDelivery::Push),
        (false, true, false) => Ok(TemplateDelivery::PullRequest),
        (false, false, true) => Ok(TemplateDelivery::Merge),
        _ => Err(exclusive_delivery_error()),
    }
}

fn delivery_supports_feedback(delivery: TemplateDelivery) -> bool {
    matches!(
        delivery,
        TemplateDelivery::PullRequest | TemplateDelivery::Merge
    )
}

fn exclusive_delivery_error() -> NativeV2CliError {
    usage("--delivery, --push, --pr, and --ship are mutually exclusive")
}

fn required_target(target: String) -> Result<String, NativeV2CliError> {
    validate_public_id(&target, "target name")?;
    Ok(target)
}

pub(super) fn validated_target(target: Option<String>) -> Result<Option<String>, NativeV2CliError> {
    if let Some(target) = &target {
        validate_public_id(target, "target name")?;
    }
    Ok(target)
}

fn optional_branch(branch: Option<String>) -> Result<Option<SourceBranchId>, NativeV2CliError> {
    branch
        .map(SourceBranchId::new)
        .transpose()
        .map_err(|error| usage(format!("invalid --branch: {error}")))
}

pub(super) fn validate_public_id(value: &str, kind: &str) -> Result<(), NativeV2CliError> {
    if value.is_empty() || value.chars().count() > 256 || value.chars().any(char::is_control) {
        return Err(usage(format!(
            "{kind} must be 1..=256 non-control characters"
        )));
    }
    Ok(())
}

pub(super) fn usage(message: impl Into<String>) -> NativeV2CliError {
    NativeV2CliError::Usage(message.into())
}
