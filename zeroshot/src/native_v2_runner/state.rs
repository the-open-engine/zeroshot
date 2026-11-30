use super::*;

#[derive(Clone, Default)]
pub(super) struct ActivityRegistry {
    state: Arc<Mutex<ActivityState>>,
}

#[derive(Default)]
struct ActivityState {
    active: BTreeMap<ActiveKey, ActiveInvocation>,
    closed_runs: BTreeSet<RunId>,
    captures: Vec<(RunId, std::sync::Weak<AtomicBool>)>,
    closed: bool,
}

struct ActiveInvocation {
    cancel: watch::Sender<bool>,
    binding: Option<SessionBinding>,
    done: watch::Sender<bool>,
}

pub(super) struct ActivityCloseTarget {
    pub(super) binding: Option<SessionBinding>,
    pub(super) done: watch::Receiver<bool>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ActiveKey {
    run_id: RunId,
    execution: ExecutionId,
}

pub(super) struct ActivityToken {
    registry: ActivityRegistry,
    key: ActiveKey,
}

impl ActivityState {
    fn cancel_captures(&mut self, run_id: Option<&RunId>) {
        self.captures.retain(|(owner, request)| {
            let Some(request) = request.upgrade() else {
                return false;
            };
            if run_id.is_none_or(|run_id| run_id == owner) {
                request.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
    }
}

impl ActivityRegistry {
    pub(super) async fn capture(
        &self,
        run_id: &RunId,
        operation: &conversations::ConversationIo,
    ) -> bool {
        let mut state = self.state.lock().await;
        if state.closed || state.closed_runs.contains(run_id) {
            return false;
        }
        state
            .captures
            .retain(|(_, request)| request.strong_count() != 0);
        state
            .captures
            .push((run_id.clone(), operation.stop_handle()));
        true
    }

    pub(super) async fn register(
        &self,
        reference: &ExecutionRef,
        cancel: watch::Sender<bool>,
    ) -> Result<ActivityToken, NodeRunnerError> {
        let key = ActiveKey {
            run_id: reference.run_id.clone(),
            execution: reference.execution,
        };
        let (done, _) = watch::channel(false);
        let mut state = self.state.lock().await;
        if state.closed || state.closed_runs.contains(&key.run_id) {
            return Err(NodeRunnerError::RunClosed);
        }
        match state.active.entry(key.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(ActiveInvocation {
                    cancel,
                    binding: None,
                    done,
                });
            }
            std::collections::btree_map::Entry::Occupied(_) => {
                return Err(NodeRunnerError::ExecutionActive);
            }
        }
        Ok(ActivityToken {
            registry: self.clone(),
            key,
        })
    }

    pub(super) async fn begin_close(&self, run_id: &RunId) -> Vec<ActivityCloseTarget> {
        let targets = {
            let mut state = self.state.lock().await;
            state.closed_runs.insert(run_id.clone());
            state.cancel_captures(Some(run_id));
            state
                .active
                .iter()
                .filter(|(key, _)| key.run_id == *run_id)
                .map(|(_, active)| close_target(active))
                .collect::<Vec<_>>()
        };
        cancel_targets(&targets);
        targets.into_iter().map(|(_, target)| target).collect()
    }

    pub(super) async fn begin_close_all(&self) -> Vec<ActivityCloseTarget> {
        let targets = {
            let mut state = self.state.lock().await;
            state.closed = true;
            state.cancel_captures(None);
            state.active.values().map(close_target).collect::<Vec<_>>()
        };
        cancel_targets(&targets);
        targets.into_iter().map(|(_, target)| target).collect()
    }
}

fn close_target(active: &ActiveInvocation) -> (watch::Sender<bool>, ActivityCloseTarget) {
    (
        active.cancel.clone(),
        ActivityCloseTarget {
            binding: active.binding.clone(),
            done: active.done.subscribe(),
        },
    )
}

fn cancel_targets(targets: &[(watch::Sender<bool>, ActivityCloseTarget)]) {
    for (cancel, _) in targets {
        let _ = cancel.send(true);
    }
}

impl ActivityToken {
    pub(super) async fn bind_session(
        &self,
        binding: SessionBinding,
    ) -> Result<(), NodeRunnerError> {
        let mut state = self.registry.state.lock().await;
        if state.closed || state.closed_runs.contains(&self.key.run_id) {
            return Err(NodeRunnerError::RunClosed);
        }
        let active = state
            .active
            .get_mut(&self.key)
            .ok_or(NodeRunnerError::Cancelled)?;
        active.binding = Some(binding);
        Ok(())
    }

    pub(super) async fn finish(self) {
        let active = self.registry.state.lock().await.active.remove(&self.key);
        if let Some(active) = active {
            let _ = active.done.send(true);
        }
    }
}

#[derive(Clone)]
pub(super) struct ManagedSession {
    inner: Arc<dyn NodeSession>,
    node: NodeName,
    closed: Arc<AtomicBool>,
    pub(super) process_slot: Arc<ProcessSlot>,
}

impl ManagedSession {
    fn new(inner: Arc<dyn NodeSession>, process_slot: Arc<ProcessSlot>, node: NodeName) -> Self {
        Self {
            inner,
            node,
            process_slot,
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn inner(&self) -> Arc<dyn NodeSession> {
        self.inner.clone()
    }

    async fn is_live(&self) -> bool {
        !self.closed.load(Ordering::SeqCst) && self.inner.is_live().await
    }

    async fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.inner.close().await;
            self.process_slot.release();
        }
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.closed, &other.closed)
    }
}

#[derive(Clone)]
pub(super) struct SessionPool {
    factory: Arc<dyn SessionFactory>,
    entries: Arc<Mutex<BTreeMap<SessionKey, SessionEntry>>>,
    restored: Arc<Mutex<conversations::ConversationSources>>,
    boundary: ReusableSessionBoundary,
    process_slots: ProcessSlots,
    // Present for run-scoped sessions when the admitted run permits workspace checkpoints.
    // The supervisor initializes this store for both new and restored runs.
    checkpoint_store_attached: Option<Arc<AtomicBool>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReusableSessionBoundary {
    Run,
    Owner,
}

#[derive(Clone, Copy)]
pub(super) struct SessionCheckout<'a> {
    pub(super) invocation: &'a NodeInvocation,
    pub(super) environment: &'a ResolvedEnvironment,
    pub(super) owner_slot: u64,
}

impl SessionPool {
    pub(super) async fn restore_conversations(
        &self,
        plan: &NodeRolePlan,
        history: &[crate::full_v1_reducer::DurableExecution],
        files: Option<conversations::ConversationFiles>,
    ) -> BTreeMap<NodeInstanceId, conversations::SteeringReceipts> {
        if self.boundary != ReusableSessionBoundary::Run {
            return BTreeMap::new();
        }
        if let Some(attached) = &self.checkpoint_store_attached {
            attached.store(true, Ordering::Release);
        }
        let mut restored = self.restored.lock().await;
        for execution in history {
            restored.entry(execution.node_instance).or_insert_with(|| {
                let node = execution.occurrence.node.clone();
                let source = files
                    .as_ref()
                    .ok_or("checkpoint has no conversation")
                    .and_then(|files| files.conversation(execution.node_instance, &node))
                    .and_then(|source| {
                        let binding = plan
                            .binding(&node)
                            .filter(|binding| {
                                session_scope(binding).ok() == Some(SessionScope::NodeInstance)
                            })
                            .ok_or("node has no reusable provider conversation")?;
                        self.factory.validate_conversation(binding, &source)?;
                        Ok(source)
                    });
                (node, source)
            });
        }
        restored
            .iter()
            .filter_map(|(instance, (_, source))| {
                Some((*instance, source.as_ref().ok()?.steering.clone()?))
            })
            .collect()
    }

    pub(super) async fn restore_session(
        &self,
        invocation: &NodeInvocation,
        session: &ManagedSession,
    ) -> Option<&'static str> {
        if session_scope(&invocation.binding).ok() != Some(SessionScope::NodeInstance) {
            return None;
        }
        let (_, source) = self
            .restored
            .lock()
            .await
            .remove(&invocation.reference.node_instance)?;
        match source {
            Ok(source) => {
                if session.inner.restore_conversation(source).await {
                    None
                } else {
                    Some("provider conversation restoration is unsupported")
                }
            }
            Err(reason) => Some(reason),
        }
    }

    pub(super) async fn capture_conversations(
        &self,
        run_id: &RunId,
        operation: conversations::ConversationIo,
        receipts: BTreeMap<NodeInstanceId, conversations::SteeringReceipts>,
    ) -> conversations::ConversationCapture {
        if self.boundary != ReusableSessionBoundary::Run {
            return conversations::ConversationCapture::default();
        }
        let mut sources = self
            .restored
            .lock()
            .await
            .iter()
            .filter(|(_, (_, source))| source.is_ok())
            .map(|(id, value)| (*id, value.clone()))
            .collect::<conversations::ConversationSources>();
        let guard = operation.cancel_on_drop();
        // Keep session ownership until the blocking copy has stopped, even if its caller drops.
        // close_run/close_all must acquire this same lock before closing provider homes.
        let entries = self.entries.clone().lock_owned().await;
        let sessions = entries
            .iter()
            .filter_map(|(key, entry)| match (key, entry) {
                (
                    SessionKey::Run {
                        run_id: owner,
                        node_instance,
                    },
                    SessionEntry::Live(session),
                ) if owner == run_id => Some((*node_instance, session.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        for (instance, session) in sessions {
            sources.insert(
                instance,
                (session.node.clone(), session.inner.conversation().await),
            );
        }
        for (instance, (_, source)) in &mut sources {
            if let Ok(source) = source
                && let Some(receipts) = receipts.get(instance)
            {
                source.steering = Some(receipts.clone());
            }
        }
        let copying = operation.clone();
        let captured = tokio::task::spawn_blocking(move || {
            let _entries = entries;
            conversations::capture_until_stopped(sources, &copying)
        })
        .await
        .unwrap_or_default();
        guard.disarm();
        captured
    }

    pub(super) fn isolated(&self) -> Self {
        Self {
            factory: self.factory.clone(),
            entries: Arc::new(Mutex::new(BTreeMap::new())),
            restored: Arc::default(),
            boundary: ReusableSessionBoundary::Run,
            process_slots: self.process_slots.clone(),
            checkpoint_store_attached: None,
        }
    }

    pub(super) fn prepares_conversations(&self) -> bool {
        self.checkpoint_store_attached
            .as_ref()
            .is_some_and(|attached| attached.load(Ordering::Acquire))
    }

    pub(super) fn new(factory: Arc<dyn SessionFactory>, workspace_checkpoints: bool) -> Self {
        Self {
            factory,
            entries: Arc::new(Mutex::new(BTreeMap::new())),
            restored: Arc::default(),
            boundary: ReusableSessionBoundary::Run,
            process_slots: ProcessSlots::default(),
            checkpoint_store_attached: workspace_checkpoints
                .then(|| Arc::new(AtomicBool::new(false))),
        }
    }

    pub(super) fn new_owner_scoped(factory: Arc<dyn SessionFactory>) -> Self {
        Self {
            factory,
            entries: Arc::new(Mutex::new(BTreeMap::new())),
            restored: Arc::default(),
            boundary: ReusableSessionBoundary::Owner,
            checkpoint_store_attached: None,
            process_slots: ProcessSlots::default(),
        }
    }

    pub(super) async fn checkout(
        &self,
        request: SessionCheckout<'_>,
        cancellation: &mut watch::Receiver<bool>,
    ) -> Result<SessionLease, NodeRunnerError> {
        let scope = session_scope(&request.invocation.binding)?;
        if scope == SessionScope::Execution {
            let session = self
                .open_session(request.invocation, request.environment, cancellation)
                .await?;
            return SessionLease::checked(session, self.clone(), SessionLeaseKind::Execution);
        }

        let key = self.reusable_key(request.invocation, request.owner_slot)?;
        self.checkout_reusable(key, request, cancellation).await
    }

    fn reusable_key(
        &self,
        invocation: &NodeInvocation,
        owner_slot: u64,
    ) -> Result<SessionKey, NodeRunnerError> {
        Ok(match self.boundary {
            ReusableSessionBoundary::Run => SessionKey::Run {
                run_id: invocation.reference.run_id.clone(),
                node_instance: invocation.reference.node_instance,
            },
            ReusableSessionBoundary::Owner => SessionKey::Owner {
                node: invocation.reference.node.clone(),
                provider_session_slot: NodeInstanceId::new(owner_slot)
                    .map_err(|_| NodeRunnerError::InvalidRole)?,
            },
        })
    }

    async fn checkout_reusable(
        &self,
        key: SessionKey,
        request: SessionCheckout<'_>,
        cancellation: &mut watch::Receiver<bool>,
    ) -> Result<SessionLease, NodeRunnerError> {
        loop {
            match self.checkout_action(&key).await? {
                CheckoutAction::Reuse(session) => {
                    return self.reuse(key, session, cancellation).await;
                }
                CheckoutAction::Wait(mut ready) => {
                    wait_for_open(&mut ready, cancellation).await?;
                }
                CheckoutAction::Open(ready) => {
                    let opened = self
                        .open_session(request.invocation, request.environment, cancellation)
                        .await;
                    return self.finish_open(key, ready, opened).await;
                }
            }
        }
    }

    async fn checkout_action(&self, key: &SessionKey) -> Result<CheckoutAction, NodeRunnerError> {
        let mut entries = self.entries.lock().await;
        match entries.get(key) {
            Some(SessionEntry::Lost) => Err(NodeRunnerError::SessionLost),
            Some(SessionEntry::Live(session)) => Ok(CheckoutAction::Reuse(session.clone())),
            Some(SessionEntry::Opening(ready)) => Ok(CheckoutAction::Wait(ready.subscribe())),
            None | Some(SessionEntry::Replaceable) => {
                let (ready, _) = watch::channel(false);
                let ready = Arc::new(ready);
                entries.insert(key.clone(), SessionEntry::Opening(ready.clone()));
                Ok(CheckoutAction::Open(ready))
            }
        }
    }

    async fn reuse(
        &self,
        key: SessionKey,
        session: ManagedSession,
        cancellation: &mut watch::Receiver<bool>,
    ) -> Result<SessionLease, NodeRunnerError> {
        let live = tokio::select! {
            biased;
            _ = wait_for_cancellation(cancellation) => return Err(NodeRunnerError::Cancelled),
            live = session.is_live() => live,
        };
        if !live {
            self.invalidate(key, session, SessionEntry::Lost).await;
            return Err(NodeRunnerError::SessionLost);
        }
        SessionLease::checked(session, self.clone(), SessionLeaseKind::Reusable(key))
    }

    async fn open_session(
        &self,
        invocation: &NodeInvocation,
        environment: &ResolvedEnvironment,
        cancellation: &mut watch::Receiver<bool>,
    ) -> Result<ManagedSession, NodeRunnerError> {
        let session = tokio::select! {
            biased;
            _ = wait_for_cancellation(cancellation) => return Err(NodeRunnerError::Cancelled),
            session = self.factory.open(invocation, environment) => session?,
        };
        let slot = match self.process_slots.acquire() {
            Ok(slot) => slot,
            Err(error) => {
                session.close().await;
                return Err(error);
            }
        };
        let session = ManagedSession::new(session, slot, invocation.reference.node.clone());
        let live = tokio::select! {
            biased;
            _ = wait_for_cancellation(cancellation) => {
                session.close().await;
                return Err(NodeRunnerError::Cancelled);
            },
            live = session.is_live() => live,
        };
        if !live {
            session.close().await;
            return Err(NodeRunnerError::SessionOpen);
        }
        Ok(session)
    }

    async fn finish_open(
        &self,
        key: SessionKey,
        ready: Arc<watch::Sender<bool>>,
        opened: Result<ManagedSession, NodeRunnerError>,
    ) -> Result<SessionLease, NodeRunnerError> {
        let mut close = None;
        let cancelled = matches!(&opened, Err(NodeRunnerError::Cancelled));
        let result = {
            let mut entries = self.entries.lock().await;
            let still_opening = matches!(
                entries.get(&key),
                Some(SessionEntry::Opening(current)) if Arc::ptr_eq(current, &ready)
            );
            if !still_opening {
                if let Ok(session) = &opened {
                    close = Some(session.clone());
                }
                Err(if cancelled {
                    NodeRunnerError::Cancelled
                } else {
                    NodeRunnerError::SessionLost
                })
            } else {
                match opened {
                    Ok(session) => {
                        entries.insert(key.clone(), SessionEntry::Live(session.clone()));
                        SessionLease::checked(
                            session,
                            self.clone(),
                            SessionLeaseKind::Reusable(key),
                        )
                    }
                    Err(error) => {
                        if error == NodeRunnerError::Cancelled {
                            entries.insert(
                                key,
                                match self.boundary {
                                    ReusableSessionBoundary::Run => SessionEntry::Lost,
                                    ReusableSessionBoundary::Owner => SessionEntry::Replaceable,
                                },
                            );
                        } else {
                            entries.remove(&key);
                        }
                        Err(error)
                    }
                }
            }
        };
        let _ = ready.send(true);
        if let Some(session) = close {
            session.close().await;
        }
        result
    }

    async fn invalidate(&self, key: SessionKey, session: ManagedSession, next: SessionEntry) {
        let mut entries = self.entries.lock().await;
        if matches!(entries.get(&key), Some(SessionEntry::Live(current)) if current.same(&session))
        {
            entries.insert(key, next);
        }
        drop(entries);
        session.close().await;
    }

    pub(super) async fn close_run(&self, run_id: &RunId) {
        if self.boundary == ReusableSessionBoundary::Owner {
            return;
        }
        self.restored.lock().await.clear();
        let mut entries = self.entries.lock().await;
        let keys = entries
            .keys()
            .filter(|key| matches!(key, SessionKey::Run { run_id: key_run_id, .. } if key_run_id == run_id))
            .cloned()
            .collect::<Vec<_>>();
        let entries_to_close = keys
            .into_iter()
            .filter_map(|key| match entries.insert(key, SessionEntry::Lost) {
                Some(SessionEntry::Live(session)) => Some(EntryToClose::Session(session)),
                Some(SessionEntry::Opening(ready)) => Some(EntryToClose::Opening(ready)),
                Some(SessionEntry::Replaceable | SessionEntry::Lost) | None => None,
            })
            .collect::<Vec<_>>();
        drop(entries);
        close_entries(entries_to_close).await;
    }

    pub(super) async fn close_bound(&self, binding: SessionBinding, terminal: bool) {
        match binding.kind {
            SessionLeaseKind::Execution => binding.session.close().await,
            SessionLeaseKind::Reusable(key) => {
                let next = if terminal {
                    SessionEntry::Lost
                } else {
                    SessionEntry::Replaceable
                };
                self.invalidate(key, binding.session, next).await;
            }
        }
    }

    pub(super) async fn close_all(&self) {
        let mut entries = self.entries.lock().await;
        let entries_to_close = entries
            .values_mut()
            .filter_map(|entry| {
                let previous = std::mem::replace(entry, SessionEntry::Lost);
                match previous {
                    SessionEntry::Live(session) => Some(EntryToClose::Session(session)),
                    SessionEntry::Opening(ready) => Some(EntryToClose::Opening(ready)),
                    SessionEntry::Replaceable | SessionEntry::Lost => None,
                }
            })
            .collect::<Vec<_>>();
        drop(entries);
        close_entries(entries_to_close).await;
    }
}

async fn close_entries(entries: Vec<EntryToClose>) {
    for entry in entries {
        match entry {
            EntryToClose::Session(session) => session.close().await,
            EntryToClose::Opening(ready) => {
                let _ = ready.send(true);
            }
        }
    }
}

async fn wait_for_ready(receiver: &mut watch::Receiver<bool>) {
    while !*receiver.borrow_and_update() {
        if receiver.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_for_open(
    ready: &mut watch::Receiver<bool>,
    cancellation: &mut watch::Receiver<bool>,
) -> Result<(), NodeRunnerError> {
    tokio::select! {
        biased;
        _ = wait_for_cancellation(cancellation) => Err(NodeRunnerError::Cancelled),
        _ = wait_for_ready(ready) => Ok(()),
    }
}

enum CheckoutAction {
    Reuse(ManagedSession),
    Wait(watch::Receiver<bool>),
    Open(Arc<watch::Sender<bool>>),
}

enum EntryToClose {
    Session(ManagedSession),
    Opening(Arc<watch::Sender<bool>>),
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum SessionKey {
    Run {
        run_id: RunId,
        node_instance: NodeInstanceId,
    },
    Owner {
        node: NodeName,
        provider_session_slot: NodeInstanceId,
    },
}

enum SessionEntry {
    Opening(Arc<watch::Sender<bool>>),
    Live(ManagedSession),
    /// The previous execution invalidated its session, so a reducer-authorized dispatch may
    /// establish a replacement. Passive session loss remains permanently fail-closed.
    Replaceable,
    Lost,
}

pub(super) struct SessionLease {
    pub(super) session: ManagedSession,
    pool: SessionPool,
    kind: SessionLeaseKind,
}

impl SessionLease {
    fn checked(
        session: ManagedSession,
        pool: SessionPool,
        kind: SessionLeaseKind,
    ) -> Result<Self, NodeRunnerError> {
        session.process_slot.begin()?;
        Ok(Self {
            session,
            pool,
            kind,
        })
    }

    pub(super) fn binding(&self) -> SessionBinding {
        SessionBinding {
            session: self.session.clone(),
            kind: self.kind.clone(),
        }
    }

    pub(super) async fn finish(self, clean: bool) {
        let slot = self.session.process_slot.clone();
        match self.kind {
            SessionLeaseKind::Execution => self.session.close().await,
            SessionLeaseKind::Reusable(_) if clean => {}
            SessionLeaseKind::Reusable(key) => {
                self.pool
                    .invalidate(key, self.session, SessionEntry::Replaceable)
                    .await;
            }
        }
        slot.end();
    }
}

#[derive(Clone)]
enum SessionLeaseKind {
    Execution,
    Reusable(SessionKey),
}

#[derive(Clone)]
pub(super) struct SessionBinding {
    session: ManagedSession,
    kind: SessionLeaseKind,
}
