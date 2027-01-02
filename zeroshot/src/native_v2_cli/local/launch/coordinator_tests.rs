use super::*;
use crate::native_v2_candidate::test_support::TestDirectory;

#[tokio::test]
async fn only_a_held_lease_can_skip_restarting_an_accepted_visit() {
    let directory = TestDirectory::new("coordinator-lease");
    let root = directory.path().canonicalize().unwrap();
    // An unavailable executable makes every attempted spawn observable.
    let backend = LocalCliBackend::new(
        root.join("state"),
        root.join("missing-executable"),
        root,
        "git".into(),
    );
    let child = RunId::new(uuid::Uuid::now_v7().to_string());
    let storage = backend.launch_storage(&child);
    prepare_private_directory(&storage).unwrap();
    assert!(backend.ensure_coordinator(&child, None).is_err());
    let lease = ControllerLease::acquire(storage.join("coordinator.lock")).unwrap();
    backend.ensure_coordinator(&child, None).unwrap();
    drop(lease);
    assert!(backend.ensure_coordinator(&child, None).is_err());
}
