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

#[test]
fn successor_observation_requires_the_last_committed_owner_after_restart() {
    let mut run = retained();
    let first = new_id();
    let next = new_id();
    run.parts.push(first.clone());
    run.work = Some(Work::new(next.clone(), false));
    let restored: Record = serde_json::from_slice(&serde_json::to_vec(&run).unwrap()).unwrap();
    assert_eq!(restored.handoff_from(&next), Some(first.clone()));
    assert_eq!(restored.handoff_from(&first), None);
    run.parts.push(next.clone());
    assert_eq!(run.handoff_from(&next), None);
}
