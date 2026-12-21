//! Shipped CLI entrypoint.

mod native_v2_target;
#[cfg(feature = "world")]
mod world_target;

use std::future::Future;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::pin::Pin;

use thiserror::Error;
use zeroshot_engine::native_v2_cli::local::{LOCAL_CONTROLLER_MODE, LocalCliBackend};
use zeroshot_engine::native_v2_cli::oecp::NamedTargetCliBackend;
use zeroshot_engine::native_v2_cli::{
    execute_native_v2_cli, parse_native_v2_args, try_execute_native_v2_preflight, serve_local_acp,
    try_execute_native_v2_static_with_terminal, AcpServeError, CtrlCDetachSignal,
    NativeV2CliBackend, NativeV2CliCommand, NativeV2CliDiagnostic, NativeV2CliError,
    ERROR_FORMAT_ENV, JSON_ERROR_FORMAT,
};
use zeroshot_engine::native_v2_portable_controller::{
    PortableControllerError, guard_controller_process, record_unloaded_startup_failure,
    run_controller_process,
};

use native_v2_target::{
    default_target_registry_path, serve_direct_target, FileTargetRegistry, NativeV2TargetConnector,
    TargetConnectorError, TargetHttpControlAuthority, TargetOecpWebSocketDialer, TargetServeError,
};
#[cfg(any(feature = "ui", feature = "world"))]
use native_v2_target::{TargetRecord, TargetRegistry};
#[cfg(feature = "ui")]
use native_v2_target::TargetRunHistoryTransport;

#[derive(Debug, Error)]
enum ProcessError {
    #[error(transparent)]
    Acp(#[from] AcpServeError),
    #[error(transparent)]
    Target(#[from] TargetConnectorError),
    #[error(transparent)]
    Cli(#[from] NativeV2CliError),
    #[error(transparent)]
    Portable(#[from] PortableControllerError),
    #[error(transparent)]
    Serve(#[from] TargetServeError),
    #[error("could not write CLI output: {0}")]
    Output(#[from] std::io::Error),
}

fn run(runtime: &tokio::runtime::Runtime) -> Result<(), ProcessError> {
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    if runtime.block_on(Box::pin(run_private_controller(&arguments)))? {
        return Ok(());
    }
    runtime.block_on(dispatch(parse_native_v2_args(arguments)?))
}

fn dispatch(
    command: NativeV2CliCommand,
) -> Pin<Box<dyn Future<Output = Result<(), ProcessError>>>> {
    // Construct only the selected command's future before polling it on the native stack.
    match command {
        NativeV2CliCommand::File(command) => Box::pin(async move {
            native_v2_target::files::execute(command, &mut std::io::stdout().lock())
                .await
                .map_err(ProcessError::from)
        }),
        NativeV2CliCommand::Acp { profile } => {
            Box::pin(async move { serve_local_acp(profile).await.map_err(ProcessError::from) })
        }
        #[cfg(feature = "world")]
        NativeV2CliCommand::WorldRender(args) => Box::pin(async move {
            let out = zeroshot_world_cli::render(zeroshot_world_cli::Clip {
                paths: args.paths,
                out: args.out,
                size: args.size,
                skin: args.skin,
                duration: args.duration,
                fps: args.fps,
                title: args.title,
                watermark: args.watermark,
                chrome: args.chrome,
            })
            .await
            .map_err(|error| NativeV2CliError::Local(error.to_string()))?;
            println!("{}", out.display());
            Ok(())
        }),
        #[cfg(not(feature = "world"))]
        NativeV2CliCommand::WorldRender(_) => Box::pin(async { Err(world_unavailable()) }),
        NativeV2CliCommand::World {
            path,
            all,
            include_agents,
            no_open,
            port,
            factory_feeds,
            agent_feeds,
            target,
        } => Box::pin(serve_world(WorldCommandOptions {
            path,
            all,
            include_agents,
            no_open,
            port,
            factory_feeds,
            agent_feeds,
            target,
        })),
        NativeV2CliCommand::Ui { listen, target } => Box::pin(serve_ui(listen, target)),
        NativeV2CliCommand::TargetServe(config) => Box::pin(async move {
            serve_direct_target(config)
                .await
                .map_err(ProcessError::from)
        }),
        command => Box::pin(run_public_command(command)),
    }
}

async fn run_private_controller(arguments: &[std::ffi::OsString]) -> Result<bool, ProcessError> {
    let Some(bootstrap) = private_controller_bootstrap(arguments)? else {
        return Ok(false);
    };
    if let Err(error) = guard_controller_process() {
        record_unloaded_startup_failure(&bootstrap, &error);
        return Err(error.into());
    }
    run_controller_process(&bootstrap).await?;
    Ok(true)
}

async fn run_public_command(command: NativeV2CliCommand) -> Result<(), ProcessError> {
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    execute_public_command(command, &mut output, stdout.is_terminal()).await
}

async fn execute_public_command(
    mut command: NativeV2CliCommand,
    output: &mut impl Write,
    is_terminal: bool,
) -> Result<(), ProcessError> {
    if try_execute_native_v2_static_with_terminal(&command, output, is_terminal)?.is_some() {
        return Ok(());
    }
    if try_execute_native_v2_preflight(&mut command, output)
        .await?
        .is_some()
    {
        return Ok(());
    }

    let mut detach = CtrlCDetachSignal;
    if is_local_command(&command) {
        return run_local_command(command, &mut detach, output).await;
    }
    run_named_target_command(command, &mut detach, output).await
}

async fn run_named_target_command(
    command: NativeV2CliCommand,
    detach: &mut CtrlCDetachSignal,
    output: &mut impl Write,
) -> Result<(), ProcessError> {
    let registry = FileTargetRegistry::new(default_target_registry_path()?);
    let authority =
        TargetHttpControlAuthority::production().map_err(TargetConnectorError::Authority)?;
    let connector = NativeV2TargetConnector::new(registry, authority, TargetOecpWebSocketDialer);
    let backend = NamedTargetCliBackend::new(connector);
    execute_backend_command(command, &backend, detach, output).await
}

async fn run_local_command(
    command: NativeV2CliCommand,
    detach: &mut CtrlCDetachSignal,
    output: &mut impl Write,
) -> Result<(), ProcessError> {
    let backend =
        LocalCliBackend::production()?.with_controller_mode(command.local_controller_mode());
    execute_backend_command(command, &backend, detach, output).await
}

async fn execute_backend_command<B: NativeV2CliBackend>(
    command: NativeV2CliCommand,
    backend: &B,
    detach: &mut CtrlCDetachSignal,
    output: &mut impl Write,
) -> Result<(), ProcessError> {
    execute_native_v2_cli(command, backend, detach, output).await?;
    Ok(())
}

fn is_local_command(command: &NativeV2CliCommand) -> bool {
    match command {
        NativeV2CliCommand::Run(run) => run.target.is_none(),
        NativeV2CliCommand::List { target, .. } => target.is_none(),
        command => run_operation_is_local(command)
            .or_else(|| management_operation_is_local(command))
            .unwrap_or(false),
    }
}

fn run_operation_is_local(command: &NativeV2CliCommand) -> Option<bool> {
    let local = match command {
        NativeV2CliCommand::Status(run)
        | NativeV2CliCommand::ForceStop(run)
        | NativeV2CliCommand::Suspend(run)
        | NativeV2CliCommand::DiscardWorkspace(run) => run.target.is_none(),
        NativeV2CliCommand::Resume(command) => command.run.target.is_none(),
        NativeV2CliCommand::ResumeDue { target, .. } => target.is_none(),
        NativeV2CliCommand::Answer { run, .. } | NativeV2CliCommand::InboxShow(run, _) => {
            run.target.is_none()
        }
        NativeV2CliCommand::InboxList { target, .. } => target.is_none(),
        NativeV2CliCommand::Steer { run, .. } => run.target.is_none(),
        NativeV2CliCommand::Vectors(command) => command.run.target.is_none(),
        NativeV2CliCommand::Vector { run, .. } => run.target.is_none(),
        NativeV2CliCommand::Checkpoints(command) => command.run.target.is_none(),
        NativeV2CliCommand::Watch(command) => command.run.target.is_none(),
        NativeV2CliCommand::Logs(command) => command.run.target.is_none(),
        NativeV2CliCommand::History(command) => command.run.target.is_none(),
        NativeV2CliCommand::Attach { run, .. } => run.target.is_none(),
        _ => return None,
    };
    Some(local)
}

fn management_operation_is_local(command: &NativeV2CliCommand) -> Option<bool> {
    let local = match command {
        NativeV2CliCommand::Memory(command) => command.is_local(),
        NativeV2CliCommand::ConnectionList(route)
        | NativeV2CliCommand::ConnectionDelete { route, .. } => route.target.is_none(),
        NativeV2CliCommand::ConnectionSet(command) => command.route.target.is_none(),
        NativeV2CliCommand::ProfileList(route)
        | NativeV2CliCommand::ProfileShow { route, .. }
        | NativeV2CliCommand::ProfileRemove { route, .. }
        | NativeV2CliCommand::ProfileDefault { route, .. } => route.target.is_none(),
        NativeV2CliCommand::ProfileSet(command) => command.route.target.is_none(),
        _ => return None,
    };
    Some(local)
}

fn private_controller_bootstrap(
    arguments: &[std::ffi::OsString],
) -> Result<Option<PathBuf>, NativeV2CliError> {
    if arguments
        .first()
        .is_none_or(|value| value != LOCAL_CONTROLLER_MODE)
    {
        return Ok(None);
    }
    if arguments.len() != 3 || arguments.get(1).is_none_or(|value| value != "--bootstrap") {
        return Err(NativeV2CliError::Usage(
            "private controller bootstrap arguments are malformed".to_owned(),
        ));
    }
    Ok(arguments.get(2).cloned().map(PathBuf::from))
}

fn main() {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments
        .first()
        .is_some_and(|arg| arg == "__active-memory-hook")
    {
        if let [_, capability] = arguments.as_slice() {
            // This hot path avoids starting Tokio's worker pool for each tool signal.
            let _ = zeroshot_engine::native_v2_cli::run_active_memory_hook(std::path::Path::new(
                capability,
            ));
        }
        return;
    }
    main_runtime();
}

fn main_runtime() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed building the Runtime");
    if let Err(error) = run(&runtime) {
        write_process_error(&error);
        std::process::exit(1);
    }
}

fn write_process_error(error: &ProcessError) {
    if std::env::var(ERROR_FORMAT_ENV).as_deref() == Ok(JSON_ERROR_FORMAT) {
        let diagnostic = process_error_diagnostic(error);
        match serde_json::to_string(&diagnostic) {
            Ok(encoded) => eprintln!("{encoded}"),
            Err(_) => eprintln!("zeroshot: {error}"),
        }
    } else {
        eprintln!("zeroshot: {error}");
        if let Some(help) = human_help(error) {
            eprintln!("{help}");
        }
    }
}

fn human_help(error: &ProcessError) -> Option<&'static str> {
    match error {
        ProcessError::Cli(error) => error.human_help(),
        _ => None,
    }
}

fn process_error_diagnostic(error: &ProcessError) -> NativeV2CliDiagnostic {
    match error {
        ProcessError::Cli(error) => error.diagnostic(),
        ProcessError::Target(error) => error.to_cli_error().diagnostic(),
        error => NativeV2CliDiagnostic::target(error.to_string()),
    }
}

#[cfg_attr(not(feature = "world"), allow(dead_code))]
struct WorldCommandOptions {
    path: Option<PathBuf>,
    all: bool,
    include_agents: bool,
    no_open: bool,
    port: Option<u16>,
    factory_feeds: Vec<String>,
    agent_feeds: Vec<String>,
    target: Option<String>,
}

async fn serve_world(options: WorldCommandOptions) -> Result<(), ProcessError> {
    #[cfg(feature = "world")]
    {
        use std::sync::Arc;
        let mut feeds = zeroshot_world_cli::factory_feeds_from_cli(&options.factory_feeds)
            .map_err(|error| NativeV2CliError::Local(error.to_string()))?;
        if let Some(target_name) = options.target {
            let registry = FileTargetRegistry::new(default_target_registry_path()?);
            let record: TargetRecord = registry.get(&target_name)?;
            let authority = TargetHttpControlAuthority::production()
                .map_err(TargetConnectorError::Authority)?;
            let hosted_feed = world_target::HostedTargetFactoryFeed::new(
                target_name,
                record,
                authority,
                tokio::runtime::Handle::current(),
            );
            feeds.push(Arc::new(hosted_feed));
        }
        zeroshot_world_cli::replay_with_readers(zeroshot_world_cli::ReplayConfig {
            path: options.path,
            all: options.all,
            include_agents: options.include_agents,
            no_open: options.no_open,
            port: options.port,
            feeds,
            agent_feeds: zeroshot_world_cli::agent_feeds_from_cli(&options.agent_feeds)
                .map_err(|error| NativeV2CliError::Local(error.to_string()))?,
            run_feeds: zeroshot_world_cli::zeroshot_world_core::feeds::RunFeedSet::new(vec![
                Arc::new(world_target::NativeRunFeed::new(
                    LocalCliBackend::production()?,
                    tokio::runtime::Handle::current(),
                )),
            ]),
        })
        .await
        .map_err(|error| NativeV2CliError::Local(error.to_string()))?;
        Ok(())
    }
    #[cfg(not(feature = "world"))]
    {
        let _ = options;
        Err(world_unavailable())
    }
}

#[cfg(not(feature = "world"))]
fn world_unavailable() -> ProcessError {
    NativeV2CliError::Local(
        concat!(
            "This build omits World. Use a native release or build with ",
            "npm --prefix world/web ci && npm --prefix world/web run build && ",
            "cargo build -p zeroshot --features world"
        )
        .to_owned(),
    )
    .into()
}

async fn serve_ui(
    listen: std::net::SocketAddr,
    target: Option<String>,
) -> Result<(), ProcessError> {
    serve_ui_with_registry_path(listen, target, default_target_registry_path).await
}

async fn serve_ui_with_registry_path(
    listen: std::net::SocketAddr,
    target: Option<String>,
    registry_path: impl FnOnce() -> Result<PathBuf, TargetConnectorError>,
) -> Result<(), ProcessError> {
    #[cfg(feature = "ui")]
    {
        let target = target
            .map(|name| resolve_ui_target(name, registry_path))
            .transpose()?;
        zeroshot_engine::profile_ui::serve_with_target(listen, target).await?;
        Ok(())
    }
    #[cfg(not(feature = "ui"))]
    {
        let _ = (listen, target, registry_path);
        let message = concat!(
            "Build the editor with npm --prefix ui ci && npm --prefix ui run build, ",
            "then cargo build -p zeroshot --features ui"
        );
        Err(NativeV2CliError::Local(message.to_owned()).into())
    }
}

#[cfg(feature = "ui")]
fn resolve_ui_target(
    name: String,
    registry_path: impl FnOnce() -> Result<PathBuf, TargetConnectorError>,
) -> Result<zeroshot_engine::profile_ui::RunHistoryTarget, ProcessError> {
    let registry = FileTargetRegistry::new(registry_path()?);
    resolve_ui_target_from_registry(name, &registry)
}

#[cfg(feature = "ui")]
fn resolve_ui_target_from_registry(
    name: String,
    registry: &impl TargetRegistry,
) -> Result<zeroshot_engine::profile_ui::RunHistoryTarget, ProcessError> {
    let target = registry.get(&name)?;
    build_ui_target(target)
}

#[cfg(feature = "ui")]
fn build_ui_target(
    target: TargetRecord,
) -> Result<zeroshot_engine::profile_ui::RunHistoryTarget, ProcessError> {
    let authority =
        TargetHttpControlAuthority::production().map_err(TargetConnectorError::Authority)?;
    let transport = TargetRunHistoryTransport::new(authority, target)
        .map_err(TargetConnectorError::Authority)?;
    Ok(zeroshot_engine::profile_ui::RunHistoryTarget::remote(
        transport,
    ))
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
