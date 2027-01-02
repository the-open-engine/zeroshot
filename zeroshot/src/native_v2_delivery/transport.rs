//! One supervised Git transport for source admission, checkout, and exact-SHA publication.
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;

use crate::execution::process::HostedProcessIdentity;
use crate::native_v2_target_authority::{NewOperatorDiagnostic, OperatorDiagnosticStore};
use crate::source_code_provider::adapters::core::network::ForgeNetwork;
use crate::source_code_provider::{SourceDeliveryCredential, SourceDeliveryError, valid_git_revision};
use super::command::{
    GitCommandContext, GitCommandFailure, GitCommandOutput, capture_sensitive_until_stopped,
    git_command,
};

mod authentication;
mod conflict;
mod materialization;
mod reconcile;
mod target;
pub(crate) use target::{integrate_review_target, observe_review_base};
pub(crate) use conflict::materialize_conflict;
pub(crate) use materialization::GitMaterializationTarget;
pub(crate) use reconcile::reconcile as reconcile_head;
use authentication::GitAuthentication;

/// Only trusted Git subprocesses receive this captured native context. It never enters a source
/// record, checkpoint, ledger, or agent environment.
#[derive(Clone)]
pub struct GitTransportConfig {
    pub git_program: PathBuf,
    pub workspace: PathBuf,
    pub home_directory: PathBuf,
    pub private_directory: PathBuf,
    pub identity: Option<HostedProcessIdentity>,
    pub local_environment: Option<BTreeMap<String, String>>,
    pub deadline: Duration,
}

impl std::fmt::Debug for GitTransportConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitTransportConfig")
            .field("git_program", &self.git_program)
            .field("workspace", &self.workspace)
            .field("home_directory", &self.home_directory)
            .field("identity", &self.identity)
            .field(
                "local_environment",
                &self.local_environment.as_ref().map(|e| e.keys()),
            )
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct GitTransport {
    stopping: Option<tokio::sync::watch::Receiver<bool>>,
    config: Arc<GitTransportConfig>,
    remote: OsString,
    commit_identity: Option<openengine_cluster_protocol::CommitIdentity>,
    commit_co_author: Option<openengine_cluster_protocol::CommitIdentity>,
    forge_network: ForgeNetwork,
    checkout_references: Vec<String>,
    diagnostics: Option<(
        openengine_cluster_protocol::RunId,
        Arc<OperatorDiagnosticStore>,
    )>,
}

struct CheckoutRequest<'a> {
    branch: &'a str,
    revision: &'a str,
}

impl GitTransport {
    #[must_use]
    pub fn new(config: GitTransportConfig, remote: impl AsRef<OsStr>) -> Self {
        Self {
            stopping: None,
            config: Arc::new(config),
            remote: remote.as_ref().to_owned(),
            commit_identity: None,
            commit_co_author: None,
            forge_network: ForgeNetwork::default(),
            checkout_references: Vec::new(),
            diagnostics: None,
        }
    }

    /// A host without a caller environment supplies the proxy and CA settings of forge HTTP.
    #[must_use]
    pub(crate) fn with_forge_network(mut self, network: &BTreeMap<String, String>) -> Self {
        self.forge_network = ForgeNetwork::from_snapshot(network);
        self
    }

    /// Forge HTTP clients sharing this transport use the caller's environment, else the host's.
    pub(crate) fn forge_network(&self) -> ForgeNetwork {
        self.config
            .local_environment
            .as_ref()
            .map_or_else(|| self.forge_network.clone(), ForgeNetwork::from_snapshot)
    }

    pub(crate) fn with_stop_request(
        mut self,
        stopping: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Self {
        self.stopping = stopping;
        self
    }

    /// Selects the author and committer of every commit this transport's workspace Git creates.
    #[must_use]
    pub(crate) fn with_commit_identity(
        mut self,
        identity: Option<openengine_cluster_protocol::CommitIdentity>,
    ) -> Self {
        self.commit_identity = identity;
        self
    }

    pub(crate) fn commit_identity(&self) -> Option<&openengine_cluster_protocol::CommitIdentity> {
        self.commit_identity.as_ref()
    }

    /// Credits `co_author` on every revision this transport's workspace Git prepares.
    #[must_use]
    pub(crate) fn with_commit_co_author(
        mut self,
        co_author: Option<openengine_cluster_protocol::CommitIdentity>,
    ) -> Self {
        self.commit_co_author = co_author;
        self
    }

    #[must_use]
    pub(crate) fn with_operator_diagnostics(
        mut self,
        run_id: openengine_cluster_protocol::RunId,
        store: Arc<OperatorDiagnosticStore>,
    ) -> Self {
        self.diagnostics = Some((run_id, store));
        self
    }

    pub(crate) fn with_checkout_references(
        mut self,
        references: Vec<String>,
    ) -> Result<Self, SourceDeliveryError> {
        if references.len() > 2
            || references
                .iter()
                .any(|reference| !valid_checkout_reference(reference))
        {
            return Err(SourceDeliveryError::Rejected);
        }
        self.checkout_references = references;
        Ok(self)
    }

    #[must_use]
    pub fn config(&self) -> &GitTransportConfig {
        &self.config
    }

    #[must_use]
    pub fn remote(&self) -> &OsStr {
        &self.remote
    }

    pub async fn read_ref(
        &self,
        branch: &str,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<Option<String>, SourceDeliveryError> {
        if !crate::source_code_provider::valid_git_branch(branch) {
            return Err(SourceDeliveryError::Rejected);
        }
        let reference = format!("refs/heads/{branch}");
        let output = self
            .execute(
                &[
                    "ls-remote".into(),
                    "--refs".into(),
                    "--".into(),
                    self.remote.clone(),
                    reference.clone().into(),
                ],
                credential,
                self.config.deadline,
            )
            .await?
            .require_success()?;
        if output.stdout_truncated() || output.stdout().len() > 4096 {
            return Err(SourceDeliveryError::identity(
                "Git remote ref observation exceeded its bound",
            ));
        }
        parse_ref(output.stdout(), &reference)
    }

    /// Reads the remote's authoritative default branch without changing checkout refs.
    pub(crate) async fn default_branch(
        &self,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<String, SourceDeliveryError> {
        let output = self
            .execute(
                &[
                    "ls-remote".into(),
                    "--symref".into(),
                    "--".into(),
                    self.remote.clone(),
                    "HEAD".into(),
                ],
                credential,
                self.config.deadline,
            )
            .await?
            .require_success()?;
        if !output.stdout_truncated() && output.stdout().len() <= 4096 {
            for line in output.stdout().lines() {
                if let Some(branch) = line
                    .strip_prefix("ref: refs/heads/")
                    .and_then(|line| line.strip_suffix("\tHEAD"))
                {
                    if crate::source_code_provider::valid_git_branch(branch) {
                        return Ok(branch.to_owned());
                    }
                }
            }
        }
        Err(SourceDeliveryError::identity(
            "remote default branch could not be resolved",
        ))
    }

    pub async fn confirm_ref(
        &self,
        branch: &str,
        revision: &str,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        match self.read_ref(branch, credential).await? {
            Some(observed) if observed == revision => Ok(()),
            observed => Err(SourceDeliveryError::identity(format!(
                "Git remote branch {branch} expected {revision}; observed {}",
                observed.as_deref().unwrap_or("absent")
            ))),
        }
    }

    pub async fn fetch_exact(
        &self,
        revision: &str,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        if !valid_git_revision(revision) {
            return Err(SourceDeliveryError::Rejected);
        }
        self.success(
            &[
                "fetch",
                "--no-tags",
                "--quiet",
                "--no-write-fetch-head",
                "--",
                self.remote.to_str().ok_or(SourceDeliveryError::Rejected)?,
                revision,
            ],
            credential,
        )
        .await?;
        self.success(
            &["cat-file", "-e", &format!("{revision}^{{commit}}")],
            credential,
        )
        .await?;
        Ok(())
    }

    /// Initializes only an engine-owned fresh staging directory, then selects the admitted commit.
    pub async fn checkout(
        &self,
        branch: &str,
        revision: &str,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        self.checkout_before(
            CheckoutRequest { branch, revision },
            credential,
            tokio::time::Instant::now() + self.config.deadline,
        )
        .await
    }

    /// Full-history context checkout, independent of the branch's current tip or existence.
    pub(crate) async fn checkout_context(
        &self,
        revision: &str,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        let deadline = tokio::time::Instant::now() + self.config.deadline;
        self.initialize_checkout(revision, credential, deadline)
            .await?;
        self.success_before(
            &[
                "fetch",
                "--tags",
                "--",
                "origin",
                "+refs/heads/*:refs/remotes/origin/*",
                revision,
            ],
            credential,
            deadline,
        )
        .await?;
        self.success_before(&["checkout", "--detach", revision], credential, deadline)
            .await?;
        let head = self
            .success_before(&["rev-parse", "HEAD"], credential, deadline)
            .await?;
        if head.stdout_truncated() || head.stdout().trim() != revision {
            return Err(SourceDeliveryError::identity(
                "context checkout revision mismatch",
            ));
        }
        Ok(())
    }

    async fn checkout_before(
        &self,
        source: CheckoutRequest<'_>,
        credential: SourceDeliveryCredential<'_>,
        deadline: tokio::time::Instant,
    ) -> Result<(), SourceDeliveryError> {
        let CheckoutRequest { branch, revision } = source;
        require_identity(branch, revision)?;
        self.initialize_checkout(revision, credential, deadline)
            .await?;
        let branch_ref = format!("refs/heads/{branch}");
        let mut references = vec!["fetch", "--no-tags", "--", "origin", &branch_ref, revision];
        references.extend(self.checkout_references.iter().map(String::as_str));
        self.success_before(&references, credential, deadline)
            .await?;
        self.retain_review_base(&self.checkout_references, credential, deadline)
            .await?;
        self.success_before(&["checkout", "--detach", revision], credential, deadline)
            .await?;
        let head = self
            .success_before(&["rev-parse", "HEAD"], credential, deadline)
            .await?;
        if head.stdout_truncated() || head.stdout().trim() != revision {
            return Err(SourceDeliveryError::identity(format!(
                "checkout revision mismatch: expected {revision}, observed {}",
                head.diagnostic().stdout.trim()
            )));
        }
        Ok(())
    }

    async fn initialize_checkout(
        &self,
        revision: &str,
        credential: SourceDeliveryCredential<'_>,
        deadline: tokio::time::Instant,
    ) -> Result<(), SourceDeliveryError> {
        self.success_before(
            &["init", "--quiet", object_format(revision)],
            credential,
            deadline,
        )
        .await?;
        self.success_before(
            &[
                "remote",
                "add",
                "origin",
                self.remote.to_str().ok_or(SourceDeliveryError::Rejected)?,
            ],
            credential,
            deadline,
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn fetch_review_references(
        &self,
        references: &[String],
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        if references.len() > 2
            || references
                .iter()
                .any(|reference| !valid_checkout_reference(reference))
        {
            return Err(SourceDeliveryError::Rejected);
        }
        let deadline = tokio::time::Instant::now() + self.config.deadline;
        let remote = self.remote.to_str().ok_or(SourceDeliveryError::Rejected)?;
        let mut args = vec!["fetch", "--no-tags", "--", remote];
        args.extend(references.iter().map(String::as_str));
        self.success_before(&args, credential, deadline).await?;
        self.retain_review_base(references, credential, deadline)
            .await
    }

    async fn retain_review_base(
        &self,
        references: &[String],
        credential: SourceDeliveryCredential<'_>,
        deadline: tokio::time::Instant,
    ) -> Result<(), SourceDeliveryError> {
        if let Some(revision) = references
            .iter()
            .find(|reference| super::valid_revision(reference))
        {
            self.success_before(
                &["update-ref", "refs/zeroshot/review/base", revision],
                credential,
                deadline,
            )
            .await?;
        }
        Ok(())
    }

    /// Create, fast-forward or delete exactly one controller-owned visit ref.
    /// A lost response is settled only by observing the intended postimage.
    pub(crate) async fn update_visit_ref(
        &self,
        branch: &str,
        change: (Option<&str>, Option<&str>),
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        let (old, new) = change;
        let Some(revision) = old.or(new) else {
            return Err(SourceDeliveryError::Rejected);
        };
        require_identity(branch, revision)?;
        if !branch.starts_with("zeroshot/visit-") {
            return Err(SourceDeliveryError::Rejected);
        }
        if let (Some(base), Some(candidate)) = (old, new) {
            require_identity(branch, candidate)?;
            self.success(
                &["merge-base", "--is-ancestor", base, candidate],
                credential,
            )
            .await?;
        }
        let observed = self.read_ref(branch, credential).await?;
        if observed.as_deref() != old {
            return Err(SourceDeliveryError::identity(format!(
                "hand-off branch {branch} changed before publication or cleanup; preserved the remote head"
            )));
        }
        if old == new {
            return Ok(());
        }
        let reference = format!("refs/heads/{branch}");
        let remote = self.remote.to_str().ok_or(SourceDeliveryError::Rejected)?;
        let result = self
            .success(
                &[
                    "push",
                    "--porcelain",
                    "--no-verify",
                    &format!("--force-with-lease={reference}:{}", old.unwrap_or_default()),
                    "--",
                    remote,
                    &format!("{}:{reference}", new.unwrap_or_default()),
                ],
                credential,
            )
            .await;
        if result
            .as_ref()
            .is_err_and(SourceDeliveryError::cleanup_unconfirmed)
        {
            return result.map(drop);
        }
        if self.read_ref(branch, credential).await?.as_deref() == new {
            return Ok(());
        }
        result?;
        Err(SourceDeliveryError::identity(format!(
            "hand-off branch {branch} did not retain its expected head"
        )))
    }

    /// Publishes the captured candidate, then confirms its exact ref through Git. A lost response
    /// is reconciled before any caller can retry the effect or route a repair.
    pub async fn push(
        &self,
        branch: &str,
        revision: &str,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        require_identity(branch, revision)?;
        let result = self
            .execute(
                &[
                    "push".into(),
                    "--porcelain".into(),
                    "--no-verify".into(),
                    "--".into(),
                    self.remote.clone(),
                    format!("{revision}:refs/heads/{branch}").into(),
                ],
                credential,
                self.config.deadline,
            )
            .await
            .and_then(GitCommandOutput::require_success);
        match result {
            Ok(_) => self.confirm_ref(branch, revision, credential).await,
            Err(mut failure) => {
                failure.classify_branch_policy(branch, revision);
                self.record_push_failure(&failure);
                if failure.cleanup_unconfirmed {
                    return Err(failure.into());
                }
                match self.confirm_ref(branch, revision, credential).await {
                    Ok(()) => Ok(()),
                    Err(error) if error.authentication_failed() || error.retryable_operation() => {
                        Err(error.with_context(failure))
                    }
                    Err(error) => Err(failure
                        .with_context(format!(
                            "push to branch `{branch}` failed; push confirmation failed: {error}"
                        ))
                        .into()),
                }
            }
        }
    }

    pub(crate) async fn success(
        &self,
        arguments: &[&str],
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<GitCommandOutput, SourceDeliveryError> {
        let args = arguments.iter().map(OsString::from).collect::<Vec<_>>();
        self.execute(&args, credential, self.config.deadline)
            .await?
            .require_success()
            .map_err(Into::into)
    }

    async fn success_before(
        &self,
        arguments: &[&str],
        credential: SourceDeliveryCredential<'_>,
        deadline: tokio::time::Instant,
    ) -> Result<GitCommandOutput, SourceDeliveryError> {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(SourceDeliveryError::api(
                None,
                "repository checkout exceeded its total deadline",
            ));
        }
        let args = arguments.iter().map(OsString::from).collect::<Vec<_>>();
        self.execute(&args, credential, remaining)
            .await?
            .require_success()
            .map_err(Into::into)
    }

    pub(crate) async fn execute(
        &self,
        arguments: &[OsString],
        credential: SourceDeliveryCredential<'_>,
        deadline: Duration,
    ) -> Result<GitCommandOutput, GitCommandFailure> {
        let mut command = self.command(&self.config.workspace);
        let authentication = GitAuthentication::prepare(&self.config, &self.remote, credential)
            .map_err(|error| super::command::preparation_failure(&command, error))?;
        if arguments.first().is_some_and(|operation| {
            matches!(operation.to_str(), Some("ls-remote" | "fetch" | "push"))
        }) {
            authentication.configure(&mut command);
        }
        command.args(arguments);
        capture_sensitive_until_stopped(
            &mut command,
            deadline,
            authentication.secrets(),
            self.stopping.clone(),
        )
        .await
    }

    pub(crate) fn workspace_git(&self) -> super::git::SystemGit {
        super::git::SystemGit::new(self.config.git_program.clone())
            .with_identity(self.config.identity)
            .with_local_environment(self.config.local_environment.clone())
            .with_commit_identity(self.commit_identity.clone())
            .with_commit_co_author(self.commit_co_author.clone())
    }

    pub(crate) fn command(&self, workspace: &Path) -> Command {
        let mut command = git_command(
            &self.config.git_program,
            workspace,
            GitCommandContext {
                identity: self.config.identity,
                local_environment: self.config.local_environment.as_ref(),
                commit_identity: self.commit_identity.as_ref(),
            },
        );
        if self.config.local_environment.is_none() {
            self.forge_network.apply_runner_git(&mut command);
            command
                .env("HOME", &self.config.home_directory)
                .env("PATH", "/usr/bin:/bin");
        }
        command
    }

    fn record_push_failure(&self, failure: &GitCommandFailure) {
        let Some((run_id, store)) = &self.diagnostics else {
            return;
        };
        store.record(NewOperatorDiagnostic {
            run_id: run_id.clone(),
            code: "git_push_failed",
            operation: "delivery.git_push",
            exit_status: failure.exit_status,
            stdout: failure.stdout.clone(),
            stderr: failure.stderr.clone(),
            stdout_truncated: failure.stdout_truncated,
            stderr_truncated: failure.stderr_truncated,
        });
    }
}

#[cfg(test)]
#[path = "transport/tests.rs"]
mod tests;

fn require_identity(branch: &str, revision: &str) -> Result<(), SourceDeliveryError> {
    if crate::source_code_provider::valid_git_branch(branch) && valid_git_revision(revision) {
        Ok(())
    } else {
        Err(SourceDeliveryError::Rejected)
    }
}

fn parse_ref(output: &str, reference: &str) -> Result<Option<String>, SourceDeliveryError> {
    let mut lines = output.lines();
    let Some(line) = lines.next() else {
        return Ok(None);
    };
    let Some((revision, name)) = line.split_once('\t') else {
        return Err(SourceDeliveryError::identity(
            "Git returned a malformed remote ref",
        ));
    };
    if name != reference || !valid_git_revision(revision) || lines.next().is_some() {
        return Err(SourceDeliveryError::identity(
            "Git remote ref did not match the requested identity",
        ));
    }
    Ok(Some(revision.to_owned()))
}

#[cfg(test)]
#[path = "transport/chaos_tests.rs"]
mod chaos_tests;

pub fn source_credential<'a>(
    token: &'a str,
    credentials: Option<&'a openengine_cluster_protocol::GitTransportCredentials>,
) -> SourceDeliveryCredential<'a> {
    use openengine_cluster_protocol::GitTransportCredentials;
    use crate::source_code_provider::SourceGitCredential;
    let credential = SourceDeliveryCredential::token(token).with_github_git_token(token);
    match credentials {
        Some(GitTransportCredentials::Https { username, password }) => {
            credential.with_git(SourceGitCredential::Https { username, password })
        }
        Some(GitTransportCredentials::Ssh {
            private_key,
            known_hosts,
        }) => credential.with_git(SourceGitCredential::Ssh {
            private_key,
            known_hosts,
        }),
        None => credential,
    }
}

pub(crate) const fn object_format(revision: &str) -> &'static str {
    if revision.len() == 64 {
        "--object-format=sha256"
    } else {
        "--object-format=sha1"
    }
}

fn valid_checkout_reference(value: &str) -> bool {
    if super::valid_revision(value) {
        return true;
    }
    value
        .strip_prefix("refs/pull/")
        .or_else(|| value.strip_prefix("refs/merge-requests/"))
        .and_then(|value| value.strip_suffix("/head"))
        .is_some_and(|number| {
            !number.starts_with('0')
                && !number.is_empty()
                && number.len() <= 20
                && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}
