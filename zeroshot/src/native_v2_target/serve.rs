use std::future::Future;
use std::sync::Arc;

use openengine_cluster_server::identity::{
    BindingAttributes, ConnectionIdentity, ConnectionIdentityConfig, PrincipalId, TenantId,
};
use thiserror::Error;
use tokio::net::TcpListener;
use url::Url;
use zeroshot_engine::native_v2_cli::{OptionalCapability as Cap, TargetServe};
use zeroshot_engine::native_v2_files::publication::ManagedPublicationStore;
use zeroshot_engine::native_v2_hosting::{
    ProductionHostingConfig, ProductionHostingError, build_target_with_policy,
};
use zeroshot_engine::native_v2_target_authority::{
    NativeV2TargetServer, OECP_PATH, OperatorDiagnosticJsonLines, OperatorDiagnosticOutput,
    TargetAuthorityError, TargetBootstrapKey,
};

use super::contract::normalize_origin;

#[path = "serve/reverse.rs"]
mod reverse;

#[derive(Debug, Error)]
pub enum TargetServeError {
    #[error(transparent)]
    Hosting(#[from] ProductionHostingError),
    #[error(transparent)]
    Authority(#[from] TargetAuthorityError),
    #[error("target configuration: {0}")]
    Configuration(&'static str),
    #[error("outbound target registration: {0}")]
    Registration(&'static str),
    #[error("direct target server I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid direct target public origin: {0}")]
    InvalidOrigin(String),
    #[cfg(feature = "ui")]
    #[error(transparent)]
    Ui(#[from] zeroshot_engine::native_v2_cli::NativeV2CliError),
}

pub async fn serve_direct_target(config: TargetServe) -> Result<(), TargetServeError> {
    if !cfg!(feature = "kubernetes")
        && (std::env::var_os("ZEROSHOT_KUBERNETES_CONFIG").is_some()
            || std::env::var_os("ZEROSHOT_KUBERNETES_WORKER").is_some())
    {
        return Err(TargetServeError::Registration(
            "this binary lacks the Kubernetes backend",
        ));
    }
    if crate::native_v2_hosting::kubernetes_coordinator()
        && (crate::native_v2_hosting::kubernetes_worker() || config.bootstrap_key_file.is_some())
    {
        return Err(TargetServeError::Registration(
            "Kubernetes coordinator conflicts with worker mode or a private bootstrap key",
        ));
    }
    if let Some(limit) = config.policy.max_concurrent_runs {
        if crate::native_v2_hosting::kubernetes_coordinator()
            || crate::native_v2_hosting::kubernetes_worker()
        {
            return Err(TargetServeError::Configuration(
                "use execution.maxConcurrentRuns to configure Kubernetes capacity",
            ));
        }
        if config.reverse.as_ref().is_none_or(|r| r.contained)
            && !crate::native_v2_hosting::supports_contained_capacity(limit)
        {
            return Err(TargetServeError::Configuration(
                "--max-concurrent-runs exceeds the contained target's process identity range",
            ));
        }
    }
    let shutdown = shutdown_signal()?;
    #[cfg(feature = "kubernetes")]
    if crate::native_v2_hosting::kubernetes_worker() {
        let key = bootstrap_key(&config)?
            .ok_or(TargetServeError::Registration("worker bootstrap required"))?;
        let files = reverse::runner_files(&config.storage)?;
        let (target, _) = prepare_target(&config, None, Some(files)).await?;
        let listener = TcpListener::bind(config.listen).await?;
        return tokio::select! {
            ()=shutdown=>Ok(()),
            result=crate::native_v2_kubernetes::worker::serve(listener,target,config.storage,key)=>result.map_err(Into::into),
        };
    }
    let (output, collector) = diagnostic_output(config.operator_diagnostics_json)?;
    let result = if let Some(reverse) = &config.reverse {
        tokio::select! {
            () = shutdown => Ok(()),
            result = reverse::serve(&config, reverse, output) => result,
        }
    } else {
        let public_origin = normalize_origin(&config.public_origin)
            .map_err(|error| TargetServeError::InvalidOrigin(error.to_string()))?;
        serve_target(&config, &public_origin, output, shutdown).await
    };
    if let Some(collector) = collector {
        let drained = collector.finish().await.map_err(TargetServeError::from);
        return result.and(drained);
    }
    result
}

fn diagnostic_output(
    enabled: bool,
) -> std::io::Result<(
    Option<OperatorDiagnosticOutput>,
    Option<OperatorDiagnosticJsonLines>,
)> {
    if !enabled {
        return Ok((None, None));
    }
    let (output, receiver) = OperatorDiagnosticOutput::channel();
    let collector = OperatorDiagnosticJsonLines::start(receiver, std::io::stdout())?;
    Ok((Some(output), Some(collector)))
}

async fn serve_target(
    config: &TargetServe,
    public_origin: &str,
    output: Option<OperatorDiagnosticOutput>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), TargetServeError> {
    tokio::pin!(shutdown);
    let (server, listener) = tokio::select! {
        biased;
        () = &mut shutdown => return Ok(()),
        prepared = prepare_server_with_output(config, public_origin, output) => prepared?,
    };
    eprintln!(
        "Zeroshot direct target listening on {} as {}",
        config.listen, public_origin
    );
    #[cfg(feature = "ui")]
    if config.bootstrap_key_file.is_none() {
        eprintln!("Zeroshot UI: {public_origin}/ui/");
    }
    serve_prepared(server, listener, shutdown).await?;
    Ok(())
}

async fn serve_prepared<F>(
    server: Arc<NativeV2TargetServer>,
    listener: TcpListener,
    shutdown: F,
) -> Result<(), TargetServeError>
where
    F: Future<Output = ()>,
{
    server.serve_until(listener, shutdown).await?;
    Ok(())
}

#[cfg(test)]
async fn prepare_server(
    config: &TargetServe,
    public_origin: &str,
) -> Result<(Arc<NativeV2TargetServer>, TcpListener), TargetServeError> {
    prepare_server_with_output(config, public_origin, None).await
}

async fn prepare_server_with_output(
    config: &TargetServe,
    public_origin: &str,
    output: Option<OperatorDiagnosticOutput>,
) -> Result<(Arc<NativeV2TargetServer>, TcpListener), TargetServeError> {
    let bootstrap_key = bootstrap_key(config)?;
    let listener = TcpListener::bind(config.listen).await?;
    let endpoint = oecp_endpoint(public_origin)?;
    let (target, controller) = prepare_target(config, output, None).await?;
    #[cfg(not(feature = "ui"))]
    let _ = controller;
    if crate::native_v2_hosting::kubernetes_coordinator() {
        let server = NativeV2TargetServer::new_direct(target, direct_identity(), endpoint)?;
        return Ok((Arc::new(server), listener));
    }
    let server = match bootstrap_key {
        Some(key) => NativeV2TargetServer::new_private(target, direct_identity(), endpoint, key)?,
        None => {
            let server = NativeV2TargetServer::new_direct(target, direct_identity(), endpoint)?;
            let server = if config.policy.offers(Cap::Memory) {
                server.with_memory_export()?
            } else {
                server
            };
            #[cfg(feature = "ui")]
            let server = if config.policy.offers(Cap::History) {
                with_ui(server, config, public_origin, &controller)?
            } else {
                server
            };
            server
        }
    };
    let server = if config.bootstrap_key_file.is_none() && config.policy.offers(Cap::Files) {
        let host = zeroshot_engine::native_v2_files::DiskFileStore::open(
            config.storage.join("files"),
            "direct-target".to_owned(),
            Arc::new(zeroshot_engine::native_v2_files::SingleAccountFiles {
                principal: "direct-target".to_owned(),
                tenant: "direct-target".to_owned(),
            }),
        )?;
        server.with_files(
            zeroshot_engine::native_v2_target_authority::TargetFilesMount {
                target: "direct-target".to_owned(),
                host: Arc::new(host),
                transfers: config.storage.join("file-transfers"),
            },
        )?
    } else {
        server
    };
    Ok((Arc::new(server), listener))
}

async fn prepare_target(
    config: &TargetServe,
    output: Option<OperatorDiagnosticOutput>,
    registered_files: Option<crate::native_v2_files::WorkspaceFiles>,
) -> Result<
    (
        Arc<zeroshot_engine::native_v2_target_authority::NativeV2TargetAuthority>,
        Arc<zeroshot_engine::native_v2_platform::NativeV2PlatformController>,
    ),
    TargetServeError,
> {
    if !crate::native_v2_hosting::kubernetes_coordinator()
        && config
            .storage
            .join("kubernetes-runs")
            .try_exists()
            .map_err(|_| ProductionHostingError::Storage)?
    {
        return Err(TargetServeError::Registration(
            "Kubernetes storage requires the Kubernetes backend",
        ));
    }
    let direct = !crate::native_v2_hosting::kubernetes_coordinator()
        && !crate::native_v2_hosting::kubernetes_worker()
        && config.bootstrap_key_file.is_none()
        && config.reverse.is_none();
    let file_store = if direct {
        Some((
            Arc::new(
                zeroshot_engine::native_v2_files::DiskFileStore::open(
                    config.storage.join("files"),
                    "direct-target".to_owned(),
                    Arc::new(zeroshot_engine::native_v2_files::SingleAccountFiles {
                        principal: "direct-target".to_owned(),
                        tenant: "direct-target".to_owned(),
                    }),
                )
                .map_err(|_| ProductionHostingError::Storage)?,
            ),
            direct_identity(),
        ))
    } else {
        None
    };
    let workspace_files = file_store.as_ref().map(|(host, identity)| {
        zeroshot_engine::native_v2_files::WorkspaceFiles {
            host: host.clone(),
            target: "direct-target".to_owned(),
            identity: identity.clone(),
            directory: config.storage.join("workspace-inputs"),
        }
    });
    let direct_chatgpt = if config.policy.provider("codex/openai")
        && !crate::native_v2_hosting::kubernetes_coordinator()
        && (direct || config.reverse.as_ref().is_some_and(|r| r.contained))
    {
        zeroshot_engine::native_v2_codex::DirectChatGpt::for_target_image()?.map(Arc::new)
    } else {
        None
    };
    let hosting = ProductionHostingConfig {
        subscription_wait: direct,
        direct_chatgpt,
        file_store: if (config.reverse.is_some() || crate::native_v2_hosting::kubernetes_worker())
            && crate::native_v2_files::captures::artifact_storage().is_some()
        {
            Some((
                Arc::new(crate::native_v2_files::captures::CaptureStore::new(
                    &config.storage,
                )),
                direct_identity(),
            ))
        } else {
            file_store
                .map(|(store, identity)| (store as Arc<dyn ManagedPublicationStore>, identity))
        },
        workspace_files: workspace_files.or(registered_files),
        run_sizes: (direct
            || config.reverse.is_some()
            || crate::native_v2_hosting::kubernetes_coordinator()
            || crate::native_v2_hosting::kubernetes_worker())
        .then(zeroshot_engine::native_v2_hosting::host_run_sizes),
        memory_storage: (config.policy.offers(Cap::Memory)
            && !crate::native_v2_hosting::kubernetes_coordinator())
        .then(|| config.storage.join("active-memory").join("lessons.sqlite3")),
        storage_root: config.storage.clone(),
        operator_diagnostic_output: output,
        forge_network: zeroshot_engine::native_v2_hosting::process_forge_network(),
        ..ProductionHostingConfig::default()
    };
    let target = if let Some(reverse) = &config.reverse {
        zeroshot_engine::native_v2_hosting::ProductionTargetControllerFactory::new(hosting)
            .registered(reverse.contained)
            .with_target_policy(config.policy.clone())
            .target_authority()
    } else {
        build_target_with_policy(hosting, config.policy.clone())?
    };
    // Establish target ownership and recovery before any reader observes the ledger.
    let controller = target.controller().await?;
    #[cfg(feature = "kubernetes")]
    let target = if crate::native_v2_hosting::kubernetes_coordinator() {
        let mut target = target;
        target.kubernetes = Some(
            crate::native_v2_kubernetes::Coordinator::start(
                &config.storage,
                controller.clone(),
                config.policy.clone(),
                config.reverse.is_some(),
            )
            .await?,
        );
        target
    } else {
        target
    };
    Ok((Arc::new(target), controller))
}

#[cfg(feature = "ui")]
fn with_ui(
    server: NativeV2TargetServer,
    config: &TargetServe,
    public_origin: &str,
    controller: &zeroshot_engine::native_v2_platform::NativeV2PlatformController,
) -> Result<NativeV2TargetServer, TargetServeError> {
    let ui = zeroshot_engine::profile_ui::UiService::for_direct_target(
        std::fs::canonicalize(&config.storage)?,
        public_origin,
        controller,
    )?;
    Ok(server.with_ui(ui)?)
}

fn bootstrap_key(config: &TargetServe) -> Result<Option<TargetBootstrapKey>, TargetServeError> {
    Ok(config
        .bootstrap_key_file
        .as_deref()
        .map(TargetBootstrapKey::load_and_unlink)
        .transpose()?)
}

#[cfg(unix)]
fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

#[cfg(not(unix))]
fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = ()>> {
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}

fn oecp_endpoint(origin: &str) -> Result<String, TargetAuthorityError> {
    let mut endpoint = Url::parse(origin)
        .map_err(|_| TargetAuthorityError::invalid("public target origin is invalid"))?;
    let scheme = match endpoint.scheme() {
        "http" => "ws",
        "https" => "wss",
        _ => {
            return Err(TargetAuthorityError::invalid(
                "public target origin is invalid",
            ));
        }
    };
    endpoint
        .set_scheme(scheme)
        .map_err(|()| TargetAuthorityError::invalid("public target origin is invalid"))?;
    endpoint.set_path(OECP_PATH);
    Ok(endpoint.into())
}

fn direct_identity() -> ConnectionIdentity {
    ConnectionIdentity::new(ConnectionIdentityConfig {
        principal: PrincipalId::new("direct-target"),
        tenant: TenantId::new("direct-target"),
        issued_at_ms: None,
        expires_at_ms: u64::MAX,
        binding_attributes: BindingAttributes::default(),
    })
}

#[cfg(test)]
#[path = "serve/tests.rs"]
mod tests;
