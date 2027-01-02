use super::{digest, error, git::Store, platform, read, save};
use crate::native_v2_contract::AdmittedRun;
use crate::native_v2_delivery::{
    DeliveryMode, SourceDeliveryCredential, is_matching_success_receipt, source_target,
    transport::{GitTransport, GitTransportConfig, source_credential},
    validation::TrustedDeliveryValidator,
};
use crate::native_v2_request::launch::LaunchVisit;
use crate::source_code_provider::adapters::core::{self, source_remote};
use openengine_cluster_protocol::{
    GitTransportCredentials, LaunchWorkspace, ResolvedGitRemote, ResolvedSource, RunId,
    SourceBranchId, SourceRevisionId,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// All arguments come from the admitted parent and its trusted controller.
pub struct LocalTransfer<'a> {
    pub(super) parent: &'a AdmittedRun,
    pub(super) workspace: &'a Path,
    pub(super) native: &'a BTreeMap<String, String>,
    pub(super) state: PathBuf,
    pub(super) store: Store<'a>,
    pub(super) attempt: Option<&'a RunId>,
    pub(super) repair: Option<&'a super::hosted::RepairRunner>,
    pub(super) validator: Option<&'a TrustedDeliveryValidator>,
    token: Option<&'a str>,
    credentials: Option<&'a GitTransportCredentials>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
enum Publication {
    Prepared,
    Creating,
    Published,
    Independent,
    Deleting,
    Deleted,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Intent {
    pub visit: String,
    pub execution: openengine_cluster_protocol::ExecutionRef,
    pub owner: RunId,
    pub source: ResolvedSource,
    pub returned: Option<String>,
    pub returning: bool,
    phase: Publication,
}

impl<'a> LocalTransfer<'a> {
    pub fn new(
        (parent, workspace, native): (&'a AdmittedRun, &'a Path, &'a BTreeMap<String, String>),
        program: &'a Path,
        state: &Path,
    ) -> Self {
        Self {
            parent,
            workspace,
            native,
            store: Store::new(program, state),
            state: state.to_owned(),
            attempt: None,
            repair: None,
            validator: None,
            token: None,
            credentials: None,
        }
    }

    #[must_use]
    pub fn with_authority(
        mut self,
        token: Option<&'a str>,
        credentials: Option<&'a GitTransportCredentials>,
        validator: Option<&'a TrustedDeliveryValidator>,
    ) -> Self {
        self.token = token;
        self.credentials = credentials;
        self.validator = validator;
        self
    }

    fn transport(&self, remote: &str) -> GitTransport {
        GitTransport::new(
            GitTransportConfig {
                git_program: self.store.program.into(),
                workspace: self.store.directory.clone(),
                home_directory: self.state.clone(),
                private_directory: self.state.clone(),
                identity: None,
                local_environment: self.store.checkout.is_none().then(|| self.native.clone()),
                deadline: Duration::from_secs(600),
            },
            remote,
        )
        .with_forge_network(self.native)
    }

    fn authority(
        &self,
        source: &ResolvedSource,
    ) -> Result<(GitTransport, SourceDeliveryCredential<'_>), String> {
        let parent = self
            .parent
            .source
            .as_ref()
            .ok_or("Git parent source missing")?;
        if source_remote(source) != source_remote(parent) || source.repository != parent.repository
        {
            return Err("hand-off remote changed after admission".into());
        }
        Ok((
            self.transport(&source_remote(source)),
            source_credential(self.token.unwrap_or_default(), self.credentials),
        ))
    }

    pub(super) fn intent(&self) -> Result<Intent, String> {
        read(&self.state.join("publication.json"))?
            .ok_or_else(|| "hand-off publication missing".into())
    }

    // Use this attempt's live credential transport while the visit retains
    // the identity of its original owner.
    pub(super) fn repair_owner(&self) -> Result<RunId, String> {
        match self.attempt {
            Some(id) => Ok(id.clone()),
            None => Ok(self.intent()?.owner),
        }
    }

    fn record(&self, intent: &Intent) -> Result<(), String> {
        save(&self.state.join("publication.json"), intent)
    }

    /// Pin the exact source before queue acceptance. A replay cannot recapture a
    /// newer workspace, branch, or default-branch selection.
    pub async fn prepare(
        &self,
        visit: &LaunchVisit,
        checkout: &Path,
    ) -> Result<ResolvedSource, String> {
        let mut intent = self.prepare_intent(visit).await?;
        if intent.phase != Publication::Independent {
            self.publish(&mut intent).await?;
        }
        self.checkout(&intent.source, checkout).await?;
        Ok(intent.source)
    }

    pub(super) async fn prepare_intent(&self, visit: &LaunchVisit) -> Result<Intent, String> {
        platform::ensure_private_directory(&self.state).map_err(error)?;
        let key = digest(visit)?;
        let intent = match read::<Intent>(&self.state.join("publication.json"))? {
            Some(saved) if saved.visit == key => saved,
            Some(_) => return Err("hand-off intent belongs to another visit".into()),
            None => {
                let (source, phase) = match &visit.launch.workspace {
                    LaunchWorkspace::ParentCheckout { .. } => {
                        let mut source = self
                            .parent
                            .source
                            .clone()
                            .ok_or("parent checkout requires Git source")?;
                        let capture = self.store.capture(self.workspace).await?;
                        self.store
                            .ancestor(source.revision.as_str(), &capture.head)
                            .await?;
                        // The unique commit distinguishes an uncertain create from a
                        // preexisting branch, even for byte-identical parent trees.
                        let nonce = uuid::Uuid::now_v7();
                        let candidate = self
                            .store
                            .commit(
                                &capture.tree,
                                &capture.head,
                                &format!("Hand-off snapshot {nonce}"),
                            )
                            .await?;
                        source.branch = super::hosted::visit_branch(visit)?;
                        source.revision = SourceRevisionId::new(candidate).map_err(error)?;
                        source.comparison = None;
                        (source, Publication::Prepared)
                    }
                    LaunchWorkspace::Repository {
                        repository,
                        branch,
                        revision,
                    } => (
                        self.repository(repository, branch.as_deref(), revision.as_deref())
                            .await?,
                        Publication::Independent,
                    ),
                    LaunchWorkspace::Fresh => {
                        return Err("fresh workspaces have no Git source".into());
                    }
                };
                let intent = Intent {
                    visit: key,
                    execution: visit.execution.clone(),
                    owner: visit.parent_run_id.clone(),
                    source,
                    phase,
                    returning: visit.launch.workspace.returns_changes(),
                    returned: None,
                };
                self.record(&intent)?;
                intent
            }
        };
        Ok(intent)
    }

    pub(super) async fn restore(
        &self,
        visit: &LaunchVisit,
        source: &ResolvedSource,
        accepted: bool,
    ) -> Result<(), String> {
        platform::ensure_private_directory(&self.state).map_err(error)?;
        let key = digest(visit)?;
        let (git, credential) = self.authority(source)?;
        let mut intent = match read::<Intent>(&self.state.join("publication.json"))? {
            Some(saved) if saved.visit == key && saved.source.revision == source.revision => saved,
            Some(_) => return Err("hand-off pin does not match the reserved visit".into()),
            None => {
                self.store.init(source.revision.as_str()).await?;
                if !accepted {
                    // The gateway knows the proposed object, but not whether Git
                    // acknowledged it. A lost private object is never recaptured.
                    git.confirm_ref(source.branch.as_str(), source.revision.as_str(), credential)
                        .await
                        .map_err(error)?;
                }
                Intent {
                    visit: key,
                    execution: visit.execution.clone(),
                    owner: visit.parent_run_id.clone(),
                    source: source.clone(),
                    returned: None,
                    returning: visit.launch.workspace.returns_changes(),
                    phase: Publication::Published,
                }
            }
        };
        intent.source = source.clone();
        if accepted {
            intent.phase = Publication::Published;
        }
        self.record(&intent)?;
        self.publish(&mut intent).await
    }

    async fn publish(&self, intent: &mut Intent) -> Result<(), String> {
        let (git, credential) = self.authority(&intent.source)?;
        let branch = intent.source.branch.as_str();
        let revision = intent.source.revision.as_str();
        if intent.phase == Publication::Published {
            return Ok(());
        }
        let remote = git.read_ref(branch, credential).await.map_err(error)?;
        match (&intent.phase, remote.as_deref()) {
            (Publication::Creating, Some(head)) if head == revision => {}
            (Publication::Prepared | Publication::Creating, None) => {
                intent.phase = Publication::Creating;
                self.record(intent)?;
                git.update_visit_ref(branch, (None, Some(revision)), credential)
                    .await
                    .map_err(error)?;
            }
            _ => {
                return Err(format!(
                    "hand-off branch {branch} is unavailable or already in use"
                ));
            }
        }
        intent.phase = Publication::Published;
        self.record(intent)
    }

    async fn repository(
        &self,
        repository: &str,
        branch: Option<&str>,
        revision: Option<&str>,
    ) -> Result<ResolvedSource, String> {
        let url = if openengine_cluster_protocol::valid_github_repository(repository) {
            core::instance::git_remote(&format!("https://github.com/{repository}.git"))
        } else {
            core::instance::git_remote(repository)
        }
        .map_err(error)?;
        let forge = core::forge_identity(&url).map_err(error)?;
        let repository = match &forge {
            Some(identity) => identity.repository.clone(),
            None => crate::native_v2_local::transport_repository(&url).map_err(error)?,
        };
        platform::ensure_private_directory(&self.store.directory).map_err(error)?;
        let git = self.transport(url.as_str());
        // A parent credential is never forwarded to an arbitrary repository.
        let credential = if self
            .parent
            .source
            .as_ref()
            .is_some_and(|s| source_remote(s) == url.as_str())
        {
            source_credential(self.token.unwrap_or_default(), self.credentials)
        } else {
            source_credential("", None)
        };
        let name = match branch {
            Some(selected) => selected.to_owned(),
            None => git.default_branch(credential).await.map_err(error)?,
        };
        let head = git
            .read_ref(&name, credential)
            .await
            .map_err(error)?
            .ok_or("selected repository branch does not exist")?;
        let revision = SourceRevisionId::new(revision.unwrap_or(&head)).map_err(error)?;
        self.store.init(revision.as_str()).await?;
        git.fetch_exact(revision.as_str(), credential)
            .await
            .map_err(error)?;
        self.store.pin(revision.as_str()).await?;
        Ok(ResolvedSource {
            repository,
            branch: SourceBranchId::new(name).map_err(error)?,
            revision,
            remote: Some(ResolvedGitRemote {
                url,
                forge,
                connection: None,
            }),
            comparison: None,
        })
    }

    async fn checkout(&self, source: &ResolvedSource, workspace: &Path) -> Result<(), String> {
        let revision = source.revision.as_str();
        let branch = source.branch.as_str();
        if !crate::source_code_provider::valid_git_branch(branch) {
            return Err("unsafe child branch".into());
        }
        fs::create_dir_all(workspace).map_err(error)?;
        if fs::read_dir(workspace).map_err(error)?.next().is_some() {
            if self.store.at(workspace, &["rev-parse", "HEAD"]).await? != revision
                || self.store.at(workspace, &["symbolic-ref", "HEAD"]).await?
                    != format!("refs/heads/{branch}")
                || self
                    .store
                    .at(workspace, &["config", "--get", "remote.origin.url"])
                    .await?
                    != source_remote(source)
            {
                return Err("child checkout differs from the pinned hand-off".into());
            }
            return Ok(());
        }
        self.store
            .at(
                workspace,
                &[
                    "init",
                    "--template=",
                    "--quiet",
                    crate::native_v2_delivery::transport::object_format(revision),
                ],
            )
            .await?;
        let retained = self
            .store
            .directory
            .to_str()
            .ok_or("invalid storage path")?;
        self.store
            .at(
                workspace,
                &["fetch", "--no-tags", "--quiet", "--", retained, revision],
            )
            .await?;
        self.store
            .at(
                workspace,
                &["remote", "add", "origin", &source_remote(source)],
            )
            .await?;
        self.store
            .at(workspace, &["checkout", "--quiet", "-b", branch, revision])
            .await?;
        if self.store.at(workspace, &["rev-parse", "HEAD"]).await? != revision {
            return Err("child checkout revision differs from the authorized snapshot".into());
        }
        Ok(())
    }

    /// Call only with the successful child's final-writer ledger receipt.
    pub async fn verify_return(
        &self,
        source: &ResolvedSource,
        receipt: &serde_json::Value,
    ) -> Result<(), String> {
        let mut intent = self.intent()?;
        let target = source_target(source, DeliveryMode::Push).map_err(error)?;
        if !intent.returning
            || intent.source != *source
            || !is_matching_success_receipt(receipt, DeliveryMode::Push, &target)
            || receipt["headBranch"].as_str() != Some(source.branch.as_str())
        {
            return Err("missing or mismatched hand-off push receipt".into());
        }
        let revision = receipt["headRevision"]
            .as_str()
            .ok_or("missing hand-off head")?;
        if let Some(old) = &intent.returned {
            return if old == revision {
                Ok(())
            } else {
                Err("verified hand-off receipt changed".into())
            };
        }
        if intent.phase != Publication::Published {
            return Err("unpublished hand-off cannot return changes".into());
        }
        let (git, credential) = self.authority(source)?;
        git.confirm_ref(source.branch.as_str(), revision, credential)
            .await
            .map_err(error)?;
        git.fetch_exact(revision, credential).await.map_err(error)?;
        self.store
            .ancestor(source.revision.as_str(), revision)
            .await?;
        self.store.supported(revision).await?;
        self.store.pin(revision).await?;
        git.confirm_ref(source.branch.as_str(), revision, credential)
            .await
            .map_err(error)?;
        intent.returned = Some(revision.to_owned());
        self.record(&intent)
    }

    /// Invoke after the last dependent checkout and recovery path releases the
    /// ref. Published independent delivery branches and review bases stay live.
    pub async fn cleanup(&self) -> Result<(), String> {
        let Some(mut intent) = read::<Intent>(&self.state.join("publication.json"))? else {
            return Ok(());
        };
        if matches!(
            intent.phase,
            Publication::Independent | Publication::Prepared | Publication::Deleted
        ) {
            return Ok(());
        }
        let (git, credential) = self.authority(&intent.source)?;
        let branch = intent.source.branch.as_str();
        let expected = intent
            .returned
            .as_deref()
            .unwrap_or(intent.source.revision.as_str());
        if let Some(observed) = git.read_ref(branch, credential).await.map_err(error)? {
            if observed != expected {
                return Err(format!(
                    "hand-off branch {branch} changed to {observed}; preserved for manual cleanup"
                ));
            }
            intent.phase = Publication::Deleting;
            self.record(&intent)?;
            git.update_visit_ref(branch, (Some(expected), None), credential)
                .await
                .map_err(error)?;
        }
        intent.phase = Publication::Deleted;
        self.record(&intent)
    }
}

/// A controller-owned record, never inferred from a worker-selected branch.
pub fn authorize_return(storage: &Path, source: &ResolvedSource) -> Result<(), String> {
    if !source.branch.as_str().starts_with("zeroshot/visit-") {
        return Err("not an assigned hand-off branch".into());
    }
    save(&storage.join("handoff-return.json"), source)
}

#[derive(Clone)]
pub struct ReturnAuthority {
    pub(super) source: ResolvedSource,
    pub(super) storage: PathBuf,
    pub(super) native: Option<BTreeMap<String, String>>,
}

impl ReturnAuthority {
    pub(crate) fn local(mut self, native: &BTreeMap<String, String>) -> Self {
        self.native = Some(native.clone());
        self
    }

    pub fn branch(&self) -> &str {
        self.source.branch.as_str()
    }

    pub fn load(storage: &Path, parent: &AdmittedRun) -> Result<Option<Self>, String> {
        let Some(source) = read::<ResolvedSource>(&storage.join("handoff-return.json"))? else {
            return Ok(None);
        };
        Self::granted(storage, parent, source).map(Some)
    }

    pub(crate) fn granted(
        storage: &Path,
        parent: &AdmittedRun,
        source: ResolvedSource,
    ) -> Result<Self, String> {
        if Some(&source) != parent.source.as_ref()
            || !source.branch.as_str().starts_with("zeroshot/visit-")
            || !super::hosted::requires_child_grant(&parent.graph.root)
        {
            return Err("hand-off delivery authority differs from admission".into());
        }
        let storage = storage.join("handoff-push");
        platform::ensure_private_directory(&storage).map_err(error)?;
        Ok(Self {
            source,
            storage,
            native: None,
        })
    }
}
