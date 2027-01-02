//! A single coordinator owns the slot and storage lifecycle. Each worker owns execution.
//! Only durable run facts cross back into the coordinator's observation ledger.
mod cluster;
mod lifecycle;
mod registered;
pub(crate) mod relay;
pub(crate) mod worker;

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use openengine_cluster_protocol::*;
use ring::hmac;
use serde::{Serialize, Deserialize};
use tokio::sync::{Mutex, oneshot};
use crate::{
    native_v2_platform::{NativeV2PlatformController, submission_digest},
    native_v2_target_authority::{TargetAuthorityError as Error, TargetAuthorityErrorKind},
    v2_run_ledger::{RunLedger, sqlite::SqliteRunLedger},
};
use cluster::Cluster;
use worker::{Command, Reply};

const RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    root: RunId,
    key: IdempotencyKey,
    digest: Sha256Digest,
    persistent: bool,
    parts: Vec<RunId>,
    #[serde(default)]
    receipts: BTreeMap<RunId, String>,
    work: Option<Work>,
    deadline: Option<u64>,
    recoverable: bool,
    deleting: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Work {
    id: RunId,
    pod: RunId,
    control: RunId,
    uid: Option<String>,
    ip: Option<IpAddr>,
    protected: bool,
    phase: Phase,
}

#[derive(Copy, Clone, PartialEq, Serialize, Deserialize)]
enum Phase {
    Preparing,
    Sent,
    Running,
    Stopping,
    Interrupted,
    Repair,
}

impl Work {
    fn new(id: RunId, protected: bool) -> Self {
        Self {
            id: id.clone(),
            pod: id,
            control: new_id(),
            uid: None,
            ip: None,
            protected,
            phase: Phase::Preparing,
        }
    }
}

impl Record {
    fn current(&self) -> Option<&RunId> {
        self.parts.last()
    }
    fn can_resume(&self) -> bool {
        self.available_at(now())
    }
    fn available_at(&self, time: u64) -> bool {
        self.work.is_none()
            && self.recoverable
            && !self.deleting
            && self.deadline.is_some_and(|deadline| time < deadline)
    }
    fn receipt(&self) -> Result<TargetRunReceipt, Error> {
        Ok(TargetRunReceipt {
            run_id: self.root.clone(),
            current_part_id: self.current().ok_or_else(busy)?.clone(),
        })
    }
}

fn busy() -> Error {
    Error::new(TargetAuthorityErrorKind::Busy, "target busy")
}
fn unavailable() -> Error {
    Error::unavailable("worker control unavailable")
}
fn new_id() -> RunId {
    RunId::new(uuid::Uuid::now_v7().to_string())
}

type Inventory = BTreeMap<RunId, Record>;

pub(crate) struct Coordinator {
    cluster: Cluster,
    storage: PathBuf,
    ledger: SqliteRunLedger,
    controller: Arc<NativeV2PlatformController>,
    policy: Option<crate::native_v2_cli::RunnerPolicy>,
    master: hmac::Key,
    admission: Mutex<()>,
    records: Mutex<Inventory>,
    relay: Option<relay::Relay>,
}

fn directory(root: &Path) -> PathBuf {
    root.join("kubernetes-runs")
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::now_v7()));
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(temp, path)?;
    fs::File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()
}

fn save(root: &Path, r: &Record) -> io::Result<()> {
    atomic_write(
        &directory(root).join(format!("{}.json", r.root.as_str())),
        &serde_json::to_vec(r)?,
    )
}

pub(crate) fn recovery(root: &Path, id: &RunId) -> WorkspaceRecovery {
    let mut result = WorkspaceRecovery::default();
    if !is_canonical_uuid_v7(id) {
        return result;
    }
    let dir = directory(root);
    let family = fs::read_to_string(dir.join(format!("{}.owner", id.as_str())))
        .unwrap_or_else(|_| id.as_str().to_owned());
    let Ok(data) = fs::read(dir.join(format!("{family}.json"))) else {
        return result;
    };
    let Ok(r) = serde_json::from_slice::<Record>(&data) else {
        return result;
    };
    if let Some(index) = r.parts.iter().position(|p| p == id) {
        result.resumed_from = index.checked_sub(1).and_then(|i| r.parts.get(i)).cloned();
        result.successor_run_id = r.parts.get(index + 1).cloned();
        result.recoverable = result.successor_run_id.is_none() && r.can_resume();
    }
    result
}

impl Coordinator {
    pub(crate) async fn start(
        storage: &Path,
        controller: Arc<NativeV2PlatformController>,
        policy: Option<crate::native_v2_cli::RunnerPolicy>,
    ) -> Result<Arc<Self>, Error> {
        let cluster = Cluster::load(storage).await.map_err(Error::invalid)?;
        let dir = directory(storage);
        if !dir.exists()
            && !controller
                .list()
                .await
                .map_err(|_| unavailable())?
                .is_empty()
        {
            return Err(Error::invalid(
                "use separate storage for Kubernetes and in-process targets",
            ));
        }
        crate::execution::platform::ensure_private_directory(&dir).map_err(|_| unavailable())?;
        let mut records = Inventory::new();
        for entry in fs::read_dir(&dir).map_err(|_| unavailable())? {
            let path = entry.map_err(|_| unavailable())?.path();
            if path.extension().is_some_and(|x| x == "json") {
                let r: Record = serde_json::from_slice(&fs::read(path).map_err(|_| unavailable())?)
                    .map_err(|_| unavailable())?;
                records.insert(r.root.clone(), r);
            }
        }
        let key = dir.join("control-key");
        if records.is_empty() && !key.try_exists().map_err(|_| unavailable())? {
            atomic_write(&key, &worker::random().map_err(|_| unavailable())?)
                .map_err(|_| unavailable())?;
        }
        let bytes = fs::read(key).map_err(|_| unavailable())?;
        if bytes.len() != 32 {
            return Err(unavailable());
        }
        let master = hmac::Key::new(hmac::HMAC_SHA256, &bytes);
        let ledger =
            SqliteRunLedger::open(storage.join("runs.sqlite3")).map_err(|_| unavailable())?;
        let relay = if cluster.upstream_proxy {
            Some(
                relay::Relay::listen(8083)
                    .await
                    .map_err(|()| unavailable())?,
            )
        } else {
            None
        };
        let coordinator = Arc::new(Self {
            policy,
            cluster,
            storage: storage.to_owned(),
            controller,
            ledger,
            master,
            admission: Mutex::new(()),
            records: Mutex::new(records),
            relay,
        });
        coordinator.reconcile().await;
        Ok(coordinator)
    }

    fn key(&self, id: &RunId) -> [u8; 32] {
        let mut key = [0; 32];
        key.copy_from_slice(hmac::sign(&self.master, id.as_str().as_bytes()).as_ref());
        key
    }

    pub(crate) fn checkpoints(&self) -> bool {
        self.cluster.checkpoints
    }

    pub(crate) fn advertise(&self, c: &mut crate::target_client::RunnerCapabilities) {
        c.cpu = self.cluster.cpu;
        c.memory_mib = self.cluster.memory_mib;
        c.slots = self.cluster.max_concurrent_runs as i16;
        c.gpu_count = None;
        c.native_login = false;
        c.native_providers.clear();
        c.memory = false;
        c.run_workspaces = false;
        c.file_inputs = false;
        c.files = false;
        c.upstream_proxy &= self.cluster.upstream_proxy;
        c.managed_mcp = false;
        c.checkpoints &= self.cluster.checkpoints;
    }

    fn capacity(&self, records: &Inventory) -> Result<(), Error> {
        if records.values().filter(|r| r.work.is_some()).count() >= self.cluster.max_concurrent_runs
        {
            return Err(busy());
        }
        Ok(())
    }

    pub(crate) async fn submit(
        self: &Arc<Self>,
        mut request: TargetRunRequest,
    ) -> Result<TargetRunReceipt, Error> {
        if request.submission.source.is_none()
            || request.submission.workspace.is_some()
            || request.checkout_connection.is_some()
            || request.requests.is_some()
        {
            return Err(Error::invalid(
                "Kubernetes runs require a resolved Git source without a target workspace",
            ));
        }
        if !is_canonical_uuid_v7(&request.run_id) {
            return Err(Error::invalid("invalid run id"));
        }
        let persistent = request.submission.runtime.workspace_checkpoints;
        let digest =
            submission_digest(&request.submission).map_err(|e| Error::invalid(e.to_string()))?;
        let key = request.submission.submission_key.clone();
        let turn = self.admission.lock().await;
        let records = self.records.lock().await;
        if let Some(r) = records.values().find(|r| r.key == key) {
            if r.digest != digest {
                return Err(Error::conflict("submission key conflict"));
            }
            return r.receipt();
        }
        if persistent && !self.cluster.checkpoints {
            return Err(Error::invalid("workspace checkpoints are disabled"));
        }
        if let Some(policy) = &self.policy {
            policy.validate(&request)?;
        }
        let runtime = &request.submission.runtime;
        Self::validate_worker(runtime)?;
        if self.policy.is_none() && request.upstream_proxy.is_some() {
            return Err(Error::invalid(
                "an upstream proxy requires an authenticated runner",
            ));
        }
        self.capacity(&records)?;
        let root = request.run_id.clone();
        self.unused(&records, &root)?;
        drop(records);
        let lease = self.bind(&root, &mut request.upstream_proxy).await?;
        let mut records = self.records.lock().await;
        let record = Record {
            root: root.clone(),
            key,
            digest,
            persistent,
            receipts: BTreeMap::new(),
            parts: vec![],
            work: Some(Work::new(root.clone(), lease.is_some())),
            deadline: None,
            recoverable: false,
            deleting: false,
        };
        let accepted = self.reserve(
            &mut records,
            record,
            (Command::Submit(Box::new(request)), lease),
        )?;
        drop(records);
        drop(turn);
        accepted.await.map_err(|_| unavailable())??;
        Ok(TargetRunReceipt {
            run_id: root.clone(),
            current_part_id: root,
        })
    }

    fn validate_worker(runtime: &RuntimePlan) -> Result<(), Error> {
        let memory = runtime.active_memory();
        if memory.graph || memory.repository || !runtime.mcp_requirements().is_empty() {
            return Err(Error::invalid(
                "Kubernetes workers do not offer persistent memory or managed MCP",
            ));
        }
        Ok(())
    }

    fn unused(&self, records: &Inventory, id: &RunId) -> Result<(), Error> {
        if !is_canonical_uuid_v7(id)
            || records.values().any(|r| {
                &r.root == id
                    || r.parts.contains(id)
                    || r.work.as_ref().is_some_and(|w| &w.id == id)
            })
        {
            return Err(Error::conflict("run id already assigned"));
        }
        Ok(())
    }

    async fn bind(
        &self,
        id: &RunId,
        scope: &mut Option<UpstreamProxy>,
    ) -> Result<Option<relay::Lease>, Error> {
        let Some(grant) = scope.take() else {
            return Ok(None);
        };
        let lease = self
            .relay
            .as_ref()
            .ok_or_else(|| Error::invalid("upstream proxy disabled"))?
            .bind(id, grant)
            .await
            .map_err(|()| unavailable())?;
        *scope = Some(lease.worker());
        Ok(Some(lease))
    }

    fn reserve(
        self: &Arc<Self>,
        records: &mut Inventory,
        r: Record,
        (command, lease): (Command, Option<relay::Lease>),
    ) -> Result<oneshot::Receiver<Result<(), Error>>, Error> {
        save(&self.storage, &r).map_err(|_| unavailable())?;
        records.insert(r.root.clone(), r.clone());
        let (tx, rx) = oneshot::channel();
        let this = self.clone();
        tokio::spawn(async move { this.drive(r, Some((command, tx)), lease).await });
        Ok(rx)
    }
}

impl Coordinator {
    pub(crate) async fn resume(
        self: &Arc<Self>,
        params: RunResumeParams,
        route: Option<(RunId, RunId)>,
        mut proxy: Option<UpstreamProxy>,
    ) -> Result<RunResumeResult, Error> {
        let root = params.run_id.clone();
        let turn = self.admission.lock().await;
        let records = self.records.lock().await;
        let r = records
            .get(&root)
            .ok_or_else(|| Error::invalid("unknown Kubernetes run"))?;
        let binding = if route.is_some() {
            use sha2::{Sha256, Digest};
            let data = serde_json::to_vec(&(
                &params.if_revision,
                &params.from,
                params.discard_workspace_changes,
            ))
            .map_err(|_| unavailable())?;
            Some(format!("{:x}", Sha256::digest(data)))
        } else {
            None
        };
        let successor = if let Some((expected, next)) = route {
            if r.parts.windows(2).any(|p| p[0] == expected && p[1] == next) {
                if r.receipts.get(&next) != binding.as_ref() {
                    return Err(Error::conflict(
                        "recovery key reused with a different selection",
                    ));
                }
                return Ok(RunResumeResult {
                    run_id: root,
                    current_part_id: next,
                    resumed_from: expected,
                });
            }
            if r.current() != Some(&expected) {
                return Err(Error::conflict("run has already continued"));
            }
            next
        } else {
            if self.policy.is_some() {
                return Err(Error::invalid(
                    "registered recovery requires an attempt identity",
                ));
            }
            new_id()
        };
        if r.work.is_some() {
            return Err(busy());
        }
        if !r.can_resume() || !self.checkpoints() {
            return Err(Error::conflict("retained workspace is unavailable"));
        }
        self.unused(&records, &successor)?;
        self.capacity(&records)?;
        let previous = r.current().ok_or_else(unavailable)?.clone();
        drop(records);
        if let Some(runtime) = &params.runtime {
            let plan = match runtime {
                RunResumeRuntime::Exact { runtime } => runtime.clone(),
                RunResumeRuntime::Uniform { runtime } => {
                    crate::native_v2_runtime_config::uniform_access_plan(runtime)
                }
            };
            Self::validate_worker(&plan)?;
            if !plan.workspace_checkpoints {
                return Err(Error::invalid("continuation requires durable checkpoints"));
            }
        }
        let lease = self.bind(&successor, &mut proxy).await?;
        let mut records = self.records.lock().await;
        let mut r = records.get(&root).cloned().ok_or_else(unavailable)?;
        if !r.can_resume() || r.current() != Some(&previous) {
            return Err(Error::conflict("retained workspace expired"));
        }
        if let Some(binding) = binding {
            r.receipts.insert(successor.clone(), binding);
        }
        r.work = Some(Work::new(successor.clone(), lease.is_some()));
        let command = Command::Resume {
            params: Box::new(params),
            previous: previous.clone(),
            successor: successor.clone(),
            proxy,
        };
        let accepted = self.reserve(&mut records, r, (command, lease))?;
        drop(records);
        drop(turn);
        accepted.await.map_err(|_| unavailable())??;
        Ok(RunResumeResult {
            run_id: root,
            current_part_id: successor,
            resumed_from: previous,
        })
    }

    pub(crate) async fn discard(
        &self,
        root: RunId,
        previous: Option<RunId>,
    ) -> Result<RunDiscardWorkspaceResult, Error> {
        if self.policy.is_some() && previous.is_none() {
            return Err(Error::invalid(
                "registered discard requires the current attempt",
            ));
        }
        let mut records = self.records.lock().await;
        let r = records
            .get_mut(&root)
            .ok_or_else(|| Error::invalid("unknown Kubernetes run"))?;
        if r.work.is_some() {
            return Err(busy());
        }
        let part_id = r.current().ok_or_else(unavailable)?.clone();
        if previous.is_some_and(|id| id != part_id) {
            return Err(Error::conflict("workspace owner changed"));
        }
        let discarded = r.deadline.is_some() && !r.deleting;
        if discarded {
            r.recoverable = false;
            r.deleting = true;
            save(&self.storage, r).map_err(|_| unavailable())?;
        }
        Ok(RunDiscardWorkspaceResult {
            run_id: root,
            part_id,
            discarded,
        })
    }

    async fn active(&self, root: &RunId) -> Result<Work, Error> {
        let records = self.records.lock().await;
        let r = if self.policy.is_some() {
            records.values().find(|r| r.current() == Some(root))
        } else {
            records.get(root)
        }
        .ok_or_else(|| Error::invalid("unknown Kubernetes attempt"))?;
        r.work
            .clone()
            .filter(|w| w.phase == Phase::Running && Some(&w.id) == r.current())
            .ok_or_else(|| Error::conflict("worker is not running"))
    }

    pub(crate) async fn force(&self, params: RunForceParams) -> Result<RunForceResult, Error> {
        let w = self.active(&params.run_id).await?;
        let command = Command::Force(RunForceParams {
            run_id: w.id.clone(),
            part_id: None,
        });
        let Reply::Forced(mut result) = self.call(&w, &command, 60).await? else {
            return Err(unavailable());
        };
        result.run_id = params.run_id;
        result.current_part_id = w.id;
        Ok(*result)
    }

    pub(crate) async fn steer(&self, mut params: RunSteerParams) -> Result<RunSteerResult, Error> {
        let w = self.active(&params.run_id).await?;
        let root = std::mem::replace(&mut params.run_id, w.id.clone());
        let Reply::Steered(mut result) = self.call(&w, &Command::Steer(params), 30).await? else {
            return Err(unavailable());
        };
        result.run_id = root;
        result.part_id = w.id;
        Ok(*result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn retained() -> Record {
        let root = new_id();
        Record {
            root: root.clone(),
            key: IdempotencyKey::new("retry").unwrap(),
            digest: Sha256Digest::new("b".repeat(64)).unwrap(),
            persistent: true,
            receipts: BTreeMap::new(),
            parts: vec![root],
            work: None,
            deadline: Some(now() + RETENTION_MS),
            recoverable: true,
            deleting: false,
        }
    }

    #[test]
    fn deadline_is_exclusive_and_discard_fences_reads() {
        let mut run = retained();
        let deadline = run.deadline.unwrap();
        assert_eq!(RETENTION_MS, 604_800_000);
        assert!(run.available_at(deadline - 1));
        assert!(!run.available_at(deadline));
        run.deleting = true;
        assert!(!run.available_at(deadline - 1));
    }

    #[test]
    fn recovery_waits_for_the_previous_worker_to_release_its_slot() {
        let mut run = retained();
        let mut work = Work::new(run.root.clone(), false);
        work.phase = Phase::Stopping;
        run.work = Some(work);
        assert!(!run.can_resume());
        run.work = None;
        assert!(run.can_resume());
    }

    #[test]
    fn accepted_lineage_survives_removing_worker_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(directory(root)).unwrap();
        let mut r = retained();
        let child = new_id();
        r.parts.push(child.clone());
        atomic_write(
            &directory(root).join(format!("{}.owner", child.as_str())),
            r.root.as_str().as_bytes(),
        )
        .unwrap();
        save(root, &r).unwrap();
        let first = recovery(root, &r.root);
        let latest = recovery(root, &child);
        assert!(!first.recoverable);
        assert_eq!(first.successor_run_id, Some(child.clone()));
        assert_eq!(latest.resumed_from, Some(r.root.clone()));
        assert!(latest.recoverable);
        r.deadline = None;
        save(root, &r).unwrap();
        assert!(!recovery(root, &child).recoverable);
        assert_eq!(r.receipt().unwrap().current_part_id, child);
    }
}
