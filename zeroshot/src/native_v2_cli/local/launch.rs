//! The local controller is the only submitter. It commits one run identity and an
//! immutable intent before a detached coordinator is allowed to start a child.
use super::*;
use std::collections::BTreeMap;
use crate::native_v2_contract::AdmittedRun;
use crate::native_v2_delivery::validation::TrustedDeliveryValidator;
use crate::native_v2_request::handoff::LocalTransfer;
use crate::native_v2_request::launch::{
    LaunchError, LaunchReply, LaunchVisit, RunLaunchController, nodes,
};
use crate::native_v2_local::LocalCompositionError;
use openengine_cluster_protocol::{
    GitTransportCredentials, LaunchWorkspace, RunRelationship, RunStatus, RunSuspension,
    RunResumeParams, RunProfileName, RunLaunchName,
};

#[path = "launch/catalog.rs"]
mod catalog;
#[path = "launch/controls.rs"]
mod controls;
#[path = "launch/coordinator.rs"]
mod coordinator;
#[path = "launch/files.rs"]
mod files;
#[path = "launch/journal.rs"]
mod journal;
pub use catalog::LaunchCatalog;
pub use coordinator::{LOCAL_COORDINATOR_MODE, run_coordinator};
use journal::{Entry, Journal, Intent, Outcome};

const CATALOG: &str = "launch-catalog.json";
pub(crate) const CAPTURE_LAUNCH_OUTPUT: &str = "capture-launch-output";
type ResultOf<T> = Result<T, NativeV2CliError>;

pub(crate) struct LaunchAuthority {
    pub environment: RunEnvironment,
    pub github_token: Option<String>,
    pub git_credentials: Option<GitTransportCredentials>,
    pub delivery_validator: Option<TrustedDeliveryValidator>,
}

struct LocalController {
    backend: LocalCliBackend,
    parent: RunId,
    part: RunId,
    admitted: AdmittedRun,
    catalog: LaunchCatalog,
    workspace: PathBuf,
    native: BTreeMap<String, String>,
    authority: LaunchAuthority,
}

fn read_catalog(root: &Path, run: &RunId) -> ResultOf<LaunchCatalog> {
    validate_local_run_id(run)?;
    let file = crate::execution::platform::private_file(
        &root.join("runs").join(run.as_str()).join(CATALOG),
        crate::execution::platform::FileAccess::Read,
    )
    .map_err(local_io)?;
    serde_json::from_reader(file).map_err(local_error)
}

pub(crate) fn launch_controller(
    admitted: &AdmittedRun,
    workspace: &Path,
    storage: &Path,
    context: (&BTreeMap<String, String>, LaunchAuthority),
) -> Result<Option<Arc<dyn RunLaunchController>>, LocalCompositionError> {
    if nodes(&admitted.graph.root).is_empty() {
        return Ok(None);
    }
    let parent = admitted
        .public_run_id
        .clone()
        .ok_or(LocalCompositionError::Storage)?;
    let root = storage
        .parent()
        .and_then(Path::parent)
        .ok_or(LocalCompositionError::Storage)?;
    let catalog = read_catalog(root, &parent).map_err(|_| LocalCompositionError::Storage)?;
    let backend = LocalCliBackend::new(
        root.to_owned(),
        std::env::current_exe().map_err(|_| LocalCompositionError::Storage)?,
        workspace.to_owned(),
        "git".into(),
    );
    Ok(Some(Arc::new(LocalController {
        backend,
        parent,
        part: RunId::new(
            storage
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or(LocalCompositionError::Storage)?,
        ),
        admitted: admitted.clone(),
        catalog,
        workspace: workspace.to_owned(),
        native: context.0.clone(),
        authority: context.1,
    })))
}

impl LocalCliBackend {
    pub(super) fn prepare_launch_storage(
        &self,
        storage: &Path,
        prepared: &PreparedLocalRun,
    ) -> ResultOf<()> {
        if let Some(catalog) = &self.launches {
            let mut file = crate::execution::platform::private_file(
                &storage.join(CATALOG),
                crate::execution::platform::FileAccess::CreateNew,
            )
            .map_err(local_io)?;
            serde_json::to_writer(&mut file, catalog.as_ref()).map_err(local_error)?;
            file.sync_all().map_err(local_io)?;
        }
        if let Some(journal) = Journal::read(&self.state_root)?
            && let Some(entry) = journal.entry(&prepared.delivery_run_id)?
        {
            let launch = &entry.intent.visit.launch;
            if !launch.artifacts.is_empty() {
                // A child teardown may remove or replace the workspace files. Capture
                // the immutable receipt before the child publishes its terminal status.
                crate::execution::platform::private_file(
                    &storage.join(CAPTURE_LAUNCH_OUTPUT),
                    crate::execution::platform::FileAccess::CreateNew,
                )
                .map_err(local_io)?
                .sync_all()
                .map_err(local_io)?;
            }
            if let Some(source) = prepared.submission.source.as_ref()
                && launch.workspace.returns_changes()
            {
                crate::native_v2_request::handoff::authorize_return(storage, source)
                    .map_err(local_error)?;
            }
        }
        Ok(())
    }

    fn launch_storage(&self, child: &RunId) -> PathBuf {
        self.state_root.join("launches").join(child.as_str())
    }
}

impl LocalController {
    fn transfer<'a>(&'a self, storage: &'a Path) -> LocalTransfer<'a> {
        LocalTransfer::new(
            (&self.admitted, &self.workspace, &self.native),
            &self.backend.git_program,
            storage,
        )
        .with_authority(
            self.authority.github_token.as_deref(),
            self.authority.git_credentials.as_ref(),
            self.authority.delivery_validator.as_ref(),
        )
    }

    async fn release_checkout(&self, child: &RunId, intent: &Intent, settled: bool) {
        // The local checkout and object pins already exist at acceptance.
        // A child without delivery never needs its remote ref again.
        if settled && intent.visit.launch.workspace.returns_changes()
            || crate::native_v2_request::handoff::hosted::checkout_only(
                &intent.visit,
                &intent.submission.graph,
            )
        {
            let storage = self.backend.launch_storage(child);
            let _ = self.transfer(&storage).cleanup().await;
        }
    }

    async fn discard_preparation(&self, visit: &LaunchVisit, child: &RunId) {
        if let Ok(files) = crate::native_v2_cli::files::workspace_files(&self.backend.state_root) {
            let _ = files.release_file_input_part(child);
        }
        if matches!(
            visit.launch.workspace,
            LaunchWorkspace::ParentCheckout { .. }
        ) {
            let storage = self.backend.launch_storage(child);
            let _ = self.transfer(&storage).cleanup().await;
        }
    }

    async fn prepare(&self, visit: &LaunchVisit, child: &RunId) -> ResultOf<Intent> {
        let profile = self
            .catalog
            .profiles
            .get(&visit.choice.profile)
            .ok_or_else(|| local_message("unknown launch profile"))?;
        let alias = RunProfileName::new(visit.choice.environment.as_str()).map_err(local_error)?;
        let environment = self
            .catalog
            .environments
            .get(&alias)
            .ok_or_else(|| local_message("unknown launch environment"))?;
        let state = &self.backend.state_root;
        let name = state
            .file_name()
            .ok_or_else(|| local_message("invalid local state root"))?
            .to_string_lossy();
        let root = state.with_file_name(format!("{name}-workspaces"));
        crate::native_v2_local::validate_workspace_state(
            &self.workspace,
            &root.join(child.as_str()),
        )
        .map_err(local_error)?;
        prepare_private_directory(&root)?;
        let workspace = root.join(child.as_str());
        if workspace.exists() {
            crate::execution::platform::open_directory(&workspace).map_err(local_io)?;
        } else {
            crate::execution::platform::create_private_directory(&workspace).map_err(local_io)?;
        }
        let workspace = workspace.canonicalize().map_err(local_io)?;
        let storage = self.backend.launch_storage(child);
        prepare_private_directory(&storage)?;
        let source = match visit.launch.workspace {
            LaunchWorkspace::Fresh => None,
            _ => Some(
                self.transfer(&storage)
                    .prepare(visit, &workspace)
                    .await
                    .map_err(local_error)?,
            ),
        };
        let mut submission = RunSubmission {
            title: openengine_cluster_protocol::RunTitle::new(format!(
                "{} · {}",
                profile.name, visit.node
            ))
            .map_err(local_error)?,
            profile_name: Some(RunLaunchName::new(profile.name.as_str()).map_err(local_error)?),
            environment_name: Some(visit.choice.environment.clone()),
            graph: profile.graph.clone(),
            runtime: profile.runtime.clone(),
            initial_input: crate::native_v2_request::launch::child_input(
                &profile.graph.initial_input,
                &visit.input,
            ),
            source,
            workspace: None,
            environment: Some(environment.clone()),
            context_sources: vec![],
            submission_key: IdempotencyKey::new(format!("launch-{}", child.as_str()))
                .map_err(local_error)?,
        };
        native_forge::materialize_local_access(
            &mut submission,
            native_forge::NativeContext {
                environment: &self.native,
                directory: &workspace,
            },
            false,
        )?;
        LocalConnectionStore::new(state.clone())
            .resolve_submission(&submission, &Default::default())?;
        let original_input = files::freeze_input(self, child, &mut submission)?;
        let harnesses = crate::harnesses::HarnessRegistry::local();
        let sizes = crate::native_v2_hosting::host_run_sizes();
        let mut admitted = NativeV2Admission
            .admit_with_context(
                submission.clone(),
                crate::native_v2_admission::NativeV2AdmissionContext::new(
                    &harnesses,
                    DeliveryPolicy::Optional,
                )
                .with_run_sizes(&sizes),
            )
            .await
            .map_err(NativeV2CliError::InvalidRun)?;
        admitted.public_run_id = Some(child.clone());
        crate::v2_run_ledger::validate_admitted_run(&admitted)?;
        Ok(Intent {
            visit: visit.clone(),
            submission,
            original_input,
            workspace,
        })
    }

    async fn check_dispatch(&self, visit: &LaunchVisit) -> Result<(), LaunchError> {
        use crate::v2_run_ledger::{NodeState, RunPhase};
        let ledger = self
            .backend
            .history_ledger(&self.part)
            .map_err(|_| LaunchError::Unavailable)?;
        let run = ledger
            .get(&self.part)
            .await
            .map_err(|_| LaunchError::Unavailable)?
            .ok_or(LaunchError::Obsolete)?;
        if run.snapshot.phase != RunPhase::Running || run.snapshot.force_stop_requested {
            return Err(LaunchError::Obsolete);
        }
        let found = run
            .snapshot
            .executions
            .values()
            .filter(|node| matches!(node.state, NodeState::Active))
            .any(|node| {
                crate::native_v2_request::launch::from_execution(
                    &self.parent,
                    &self.admitted.graph.root,
                    &node.reference,
                    &node.input,
                )
                .is_ok_and(|expected| expected == *visit)
            });
        if found {
            Ok(())
        } else {
            Err(LaunchError::Obsolete)
        }
    }

    fn valid_visit(&self, visit: &LaunchVisit) -> bool {
        self.parent == visit.parent_run_id
            && nodes(&self.admitted.graph.root).into_iter().any(|node| {
                node.name == visit.node
                    && node.launch.as_deref() == Some(&visit.launch)
                    && RunRelationship::from_worker(node.worker.as_str()) == Some(visit.kind)
                    && visit.launch.candidates().any(|(name, alias)| {
                        name == &visit.choice.profile && alias == &visit.choice.environment
                    })
            })
    }

    async fn observe(&self, visit: &LaunchVisit, entry: Entry) -> Result<LaunchReply, LaunchError> {
        if entry.intent.visit != *visit {
            return Err(LaunchError::Obsolete);
        }
        // The journal commit may have survived an interrupted coordinator spawn.
        if !entry.done && entry.result.is_none() {
            self.backend
                .ensure_coordinator(&entry.child, Some(&self.native))
                .map_err(|_| LaunchError::Unavailable)?;
        }
        if visit.kind == RunRelationship::Trigger {
            self.release_checkout(&entry.child, &entry.intent, false)
                .await;
            return Ok(LaunchReply::Accepted {
                run_id: entry.child,
            });
        }
        if entry.cancelled {
            // Only the coordinator can confirm that the child has stopped.
            self.release_checkout(&entry.child, &entry.intent, true)
                .await;
            return Ok(LaunchReply::Failed {
                run_id: entry.child,
                reason: "child run cancelled".into(),
            });
        }
        let Some(outcome) = entry.result else {
            return Ok(LaunchReply::Accepted {
                run_id: entry.child,
            });
        };
        let mut reply = outcome.reply;
        if visit.launch.workspace.returns_changes()
            && matches!(reply, LaunchReply::Succeeded { .. })
        {
            let storage = self.backend.launch_storage(&entry.child);
            let transfer = self.transfer(&storage);
            let verified = match (
                entry.intent.submission.source.as_ref(),
                outcome.receipt.as_ref(),
            ) {
                (Some(source), Some(receipt)) => transfer.verify_return(source, receipt).await,
                _ => Err("missing child delivery receipt".to_owned()),
            };
            if let Err(reason) = verified {
                reply = LaunchReply::Failed {
                    run_id: entry.child.clone(),
                    reason: reason.chars().take(512).collect(),
                }
            }
        }
        self.release_checkout(&entry.child, &entry.intent, true)
            .await;
        Journal::open(&self.backend.state_root)
            .and_then(|db| db.done(&entry.child))
            .map_err(|_| LaunchError::Unavailable)?;
        Ok(reply)
    }
}

#[async_trait]
impl RunLaunchController for LocalController {
    async fn sync(&self, visit: &LaunchVisit) -> Result<LaunchReply, LaunchError> {
        if !self.valid_visit(visit) {
            return Err(LaunchError::Obsolete);
        }
        let root = &self.backend.state_root;
        if let Some(existing) = Journal::open(root)
            .and_then(|db| db.lookup(visit))
            .map_err(|_| LaunchError::Unavailable)?
        {
            return self.observe(visit, existing).await;
        }
        self.check_dispatch(visit).await?;
        let child = Journal::open(root)
            .map_err(|_| LaunchError::Unavailable)?
            .reserve(visit)?;
        let storage = self.backend.launch_storage(&child);
        prepare_private_directory(&storage).map_err(|_| LaunchError::Unavailable)?;
        let _prepare = ControllerLease::acquire(storage.join("prepare.lock"))
            .map_err(|_| LaunchError::Unavailable)?;
        let intent = match Box::pin(self.prepare(visit, &child)).await {
            Ok(intent) => intent,
            Err(error) => {
                self.discard_preparation(visit, &child).await;
                return Ok(LaunchReply::Refused {
                    reason: error.to_string().chars().take(512).collect(),
                });
            }
        };
        if let Err(error) = self.check_dispatch(visit).await {
            if error == LaunchError::Obsolete {
                self.discard_preparation(visit, &child).await;
            }
            return Err(error);
        }
        Journal::open(root)
            .and_then(|mut db| db.accept(&child, &intent))
            .map_err(|_| LaunchError::Unavailable)?;
        self.backend
            .ensure_coordinator(&child, Some(&self.native))
            .map_err(|_| LaunchError::Unavailable)?;
        self.release_checkout(&child, &intent, false).await;
        Ok(LaunchReply::Accepted { run_id: child })
    }

    async fn abandon(&self, visit: &LaunchVisit) -> Result<(), LaunchError> {
        if visit.kind == RunRelationship::Trigger {
            return Ok(());
        }
        let db = Journal::open(&self.backend.state_root).map_err(|_| LaunchError::Unavailable)?;
        if let Some(entry) = db.lookup(visit).map_err(|_| LaunchError::Unavailable)? {
            if entry.intent.visit != *visit {
                return Err(LaunchError::Obsolete);
            }
            db.cancel(&entry.child)
                .map_err(|_| LaunchError::Unavailable)?;
            self.release_checkout(&entry.child, &entry.intent, true)
                .await;
        }
        Ok(())
    }

    async fn reconcile(
        &self,
        retained: &[LaunchVisit],
        context: crate::native_v2_request::launch::Reconciliation,
    ) -> Result<(), LaunchError> {
        let mut paths = vec![];
        for visit in retained
            .iter()
            .filter(|v| v.launch.workspace.returns_changes())
        {
            let entry = Journal::open(&self.backend.state_root)
                .and_then(|db| db.lookup(visit))
                .map_err(|_| LaunchError::Unavailable)?
                .ok_or(LaunchError::Obsolete)?;
            if entry.cancelled
                || entry.intent.visit != *visit
                || !matches!(
                    entry.result.map(|o| o.reply),
                    Some(LaunchReply::Succeeded { .. })
                )
            {
                return Err(LaunchError::Obsolete);
            }
            paths.push(self.backend.launch_storage(&entry.child));
        }
        if paths.is_empty() {
            return Ok(());
        }
        let transfers = paths
            .iter()
            .map(|path| self.transfer(path))
            .collect::<Vec<_>>();
        let storage = self.backend.launch_storage(&self.parent);
        prepare_private_directory(&storage).map_err(|_| LaunchError::Unavailable)?;
        crate::native_v2_request::handoff::reconcile(
            &transfers,
            &self.authority.environment,
            &storage,
            context,
        )
        .await
        .map_err(|_| LaunchError::Reconciliation)
    }
}
