use super::*;

type Admission = (Command, oneshot::Sender<Result<(), Error>>);

impl Record {
    pub(super) fn handoff_from(&self, id: &RunId) -> Option<RunId> {
        self.current().filter(|previous| *previous != id).cloned()
    }
}

impl Coordinator {
    pub(super) async fn reconcile(self: &Arc<Self>) {
        for r in self
            .records
            .lock()
            .await
            .values()
            .filter(|r| r.work.is_some())
            .cloned()
        {
            let this = self.clone();
            tokio::spawn(async move {
                this.drive(r, None, None).await;
            });
        }
        let owner = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(this) = owner.upgrade() {
                this.collect().await;
                drop(this);
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }

    async fn collect(&self) {
        let mut queue = Vec::new();
        {
            let mut records = self.records.lock().await;
            for r in records.values_mut().filter(|r| r.work.is_none()) {
                if r.deadline.is_some_and(|t| t <= now()) {
                    r.deleting = true;
                    r.recoverable = false;
                }
                if r.deleting && save(&self.storage, r).is_ok() {
                    queue.push(r.root.clone());
                }
            }
        }
        for root in queue {
            if self.discard_claim(&root).await {
                let mut records = self.records.lock().await;
                if let Some(r) = records.get_mut(&root) {
                    r.deleting = false;
                    r.deadline = None;
                    let _ = save(&self.storage, r);
                }
            }
        }
    }

    async fn discard_claim(&self, root: &RunId) -> bool {
        match self.cluster.discard(root.as_str()).await {
            Ok(removed) => removed,
            Err(err) => {
                eprintln!("workspace cleanup pending for {}: {err}", root.as_str());
                false
            }
        }
    }

    async fn publish(&self, r: &Record) {
        while save(&self.storage, r).is_err() {
            eprintln!("cannot persist Kubernetes attempt {}", r.root.as_str());
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        self.records.lock().await.insert(r.root.clone(), r.clone());
    }

    async fn prepare(&self, r: &Record, w: &mut Work) -> Result<(), Error> {
        let bootstrap = self
            .key(&w.control)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let launch = cluster::Launch {
            run: r.root.as_str(),
            attempt: w.pod.as_str(),
            bootstrap: &bootstrap,
            persistent: r.persistent,
            retained: !r.parts.is_empty() || w.phase == Phase::Repair,
            relay: self.cluster.relay.as_deref(),
        };
        let pod = self
            .cluster
            .launch(launch)
            .await
            .map_err(Error::unavailable)?;
        w.uid = Some(pod.uid);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        let mut reason = None;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let pod = self
                .cluster
                .observe(w.pod.as_str())
                .await
                .map_err(Error::unavailable)?
                .ok_or_else(unavailable)?;
            if Some(&pod.uid) != w.uid.as_ref() || pod.stopped {
                return Err(unavailable());
            }
            reason = pod.reason;
            w.ip = pod.ip.and_then(|s| s.parse().ok());
            if w.ip.is_some()
                && matches!(self.call(w, &Command::Ready, 3).await, Ok(Reply::Accepted))
            {
                return Ok(());
            }
        }
        Err(Error::unavailable(
            reason.unwrap_or_else(|| "worker startup timed out".into()),
        ))
    }

    pub(super) async fn call(
        &self,
        w: &Work,
        command: &Command,
        seconds: u64,
    ) -> Result<Reply, Error> {
        if self.policy.is_none() {
            return self.worker_call(w, command, seconds).await;
        }
        let copies = self.stage_answer_files(w, command).await?;
        let reply = self.worker_call(w, command, seconds).await?;
        self.release_answer_copies(copies).await;
        Ok(reply)
    }

    pub(super) async fn worker_call(
        &self,
        w: &Work,
        command: &Command,
        seconds: u64,
    ) -> Result<Reply, Error> {
        tokio::time::timeout(
            Duration::from_secs(seconds),
            worker::call(
                w.ip.ok_or_else(unavailable)?,
                &self.key(&w.control),
                command,
            ),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?
        .map_err(Error::invalid)
    }

    async fn stop(&self, w: &Work) {
        loop {
            match self.cluster.cleanup(w.pod.as_str(), w.uid.as_deref()).await {
                Ok(true) => return,
                Ok(false) => (),
                Err(e) => eprintln!("worker cleanup pending for {}: {e}", w.pod.as_str()),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    // Commit history before exposing a receipt, and terminal evidence before releasing a claim.
    async fn sync(&self, r: &mut Record, w: &Work) -> Result<Option<bool>, Error> {
        let id = &w.id;
        let after = self
            .ledger
            .mirror_cursor(id)
            .await
            .map_err(|_| unavailable())?;
        let reply = self
            .call(
                w,
                &Command::Observe {
                    id: id.clone(),
                    previous: r.handoff_from(id),
                    after,
                },
                15,
            )
            .await?;
        let observation = match reply {
            Reply::Missing => return Ok(None),
            Reply::Page(page) => page,
            _ => return Err(unavailable()),
        };
        if id == &r.root
            && (observation.page["submissionKey"] != r.key.as_str()
                || observation.page["submissionDigest"] != r.digest.as_str())
        {
            return Err(Error::conflict("worker submission identity changed"));
        }
        if self.policy.is_some() {
            self.copy_publications(w, observation.publications).await?;
        }
        observation
            .checkpoints
            .install(&crate::native_v2_hosting::worker_index(&self.storage, id))
            .map_err(|_| unavailable())?;
        let (_, terminal) = self
            .ledger
            .import_page(id, after, observation.page)
            .await
            .map_err(|_| unavailable())?;
        if r.current() != Some(id) {
            atomic_write(
                &directory(&self.storage).join(format!("{}.owner", id.as_str())),
                r.root.as_str().as_bytes(),
            )
            .map_err(|_| unavailable())?;
            r.parts.push(id.clone());
            r.deadline = None;
            r.recoverable = false;
        }
        if terminal {
            let stored = self
                .ledger
                .get(id)
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?;
            let failed = matches!(
                stored.snapshot.terminal,
                Some(TerminalResult::Failed { .. })
            );
            let suspended = stored.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended;
            if (failed || suspended) && r.persistent && !stored.snapshot.force_stop_requested {
                r.deadline = Some(
                    stored
                        .snapshot
                        .terminal_recorded_at
                        .map_or_else(now, |t| t.get())
                        .saturating_add(RETENTION_MS),
                );
                r.recoverable = observation.recoverable;
            } else {
                r.deleting = r.persistent;
            }
        }
        Ok(Some(terminal))
    }

    pub(super) async fn drive(
        &self,
        mut r: Record,
        admission: Option<Admission>,
        mut lease: Option<relay::Lease>,
    ) {
        let Some(mut w) = r.work.take() else { return };
        let mut pending = self.begin(&mut r, &mut w, admission).await;
        let mut failures = 0;
        loop {
            match w.phase {
                Phase::Interrupted | Phase::Stopping => {
                    drop(lease.take());
                    r.work = Some(w.clone());
                    self.publish(&r).await;
                    self.stop(&w).await;
                    if w.phase == Phase::Stopping {
                        break;
                    }
                    if !r.persistent {
                        if let Ok(Some(stored)) = self.ledger.get(&w.id).await
                            && stored.snapshot.terminal.is_none()
                            && self.controller.finish_lost_runtime(&stored).await.is_err()
                        {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            continue;
                        }
                        break;
                    }
                    w.pod = new_id();
                    w.control = new_id();
                    w.phase = Phase::Repair;
                    w.protected = false;
                    w.uid = None;
                    w.ip = None;
                    r.work = Some(w.clone());
                    self.publish(&r).await;
                }
                Phase::Repair => {
                    // Reopen the original ledger only after writer termination. No command
                    // containing a graph or credentials is sent to a maintenance worker.
                    match self.prepare(&r, &mut w).await {
                        Ok(()) => {
                            w.phase = Phase::Sent;
                            r.work = Some(w.clone());
                            self.publish(&r).await;
                        }
                        Err(err) => {
                            eprintln!("Kubernetes ledger recovery pending: {err}");
                            w.phase = Phase::Interrupted;
                            tokio::time::sleep(Duration::from_secs(10)).await;
                        }
                    }
                }
                Phase::Sent | Phase::Running => {
                    match self.sync(&mut r, &w).await {
                        Ok(Some(terminal)) => {
                            failures = 0;
                            let changed = w.phase != Phase::Running || terminal;
                            w.phase = if terminal {
                                Phase::Stopping
                            } else {
                                Phase::Running
                            };
                            if changed {
                                r.work = Some(w.clone());
                                self.publish(&r).await;
                            }
                            if let Some(tx) = pending.take() {
                                let _ = tx.send(Ok(()));
                            }
                        }
                        Ok(None) if w.pod != w.id => {
                            w.phase = Phase::Stopping;
                            continue;
                        }
                        result => {
                            failures += 1;
                            if let Err(err) = result
                                && failures % 10 == 1
                            {
                                eprintln!("worker observation delayed: {err}");
                            }
                            if self.lost_worker(&w, failures).await {
                                w.phase = Phase::Interrupted;
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Phase::Preparing => unreachable!(),
            }
        }
        self.release(r).await;
        if let Some(tx) = pending {
            let _ = tx.send(Err(unavailable()));
        }
    }

    async fn lost_worker(&self, w: &Work, failures: usize) -> bool {
        if failures < 5 {
            return false;
        }
        match self.cluster.observe(w.pod.as_str()).await {
            Ok(Some(pod)) => pod.stopped || failures >= 120,
            Ok(None) => true,
            Err(_) => false,
        }
    }

    async fn begin(
        &self,
        r: &mut Record,
        w: &mut Work,
        admission: Option<Admission>,
    ) -> Option<oneshot::Sender<Result<(), Error>>> {
        let mut pending = None;
        if let Some((command, tx)) = admission {
            match self.prepare(r, w).await {
                Err(err) => {
                    eprintln!("Kubernetes worker preparation failed: {err}");
                    let _ = tx.send(Err(err));
                    w.phase = Phase::Stopping;
                }
                Ok(()) => {
                    w.phase = Phase::Sent;
                    r.work = Some(w.clone());
                    self.publish(r).await;
                    match self.call(w, &command, 120).await {
                        // The volume can still exist after its workspace was discarded.
                        // Persist the loss and wait for teardown before replying.
                        Ok(Reply::WorkspaceGone) => {
                            r.recoverable = false;
                            w.phase = Phase::Stopping;
                            pending = Some(tx);
                        }
                        Err(e) if e.kind() == TargetAuthorityErrorKind::Invalid => {
                            let _ = tx.send(Err(e));
                            w.phase = Phase::Stopping;
                        }
                        _ => pending = Some(tx),
                    }
                }
            }
        } else if w.phase == Phase::Preparing {
            w.phase = Phase::Stopping;
        } else if w.protected && matches!(w.phase, Phase::Sent | Phase::Running) {
            // A process restart loses the in-memory gateway grant. Never reissue it.
            w.phase = Phase::Interrupted;
        }
        pending
    }

    async fn release(&self, mut r: Record) {
        r.work = None;
        if r.parts.is_empty() {
            r.deleting = r.persistent;
        }
        if r.deleting {
            while !self.discard_claim(&r.root).await {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            r.deleting = false;
            r.deadline = None;
        }
        if r.parts.is_empty() {
            let path = directory(&self.storage).join(format!("{}.json", r.root.as_str()));
            while let Err(err) = fs::remove_file(&path) {
                if err.kind() == io::ErrorKind::NotFound {
                    break;
                }
                eprintln!(
                    "Kubernetes record cleanup pending for {}: {err}",
                    r.root.as_str()
                );
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            self.records.lock().await.remove(&r.root);
        } else {
            self.publish(&r).await;
        }
    }
}
