use super::*;
use std::collections::BTreeMap;
use openengine_cluster_protocol::{
    FieldName, PublishedFile, PublishedFiles, RunId, UnixTimestampMillis,
};
use crate::execution::driver::DriverCancellation;
use crate::native_v2_files::publication::{
    LocalFilePublisher, RunFilePublisher, open_local_publication,
};

fn transfer(bytes: &[u8]) -> std::fs::File {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(bytes).unwrap();
    std::io::Seek::rewind(&mut file).unwrap();
    file
}
fn now(value: u64) -> UnixTimestampMillis {
    UnixTimestampMillis::new(value).unwrap()
}
fn paths() -> BTreeMap<FieldName, String> {
    BTreeMap::from([(FieldName::new("report").unwrap(), "report".to_owned())])
}
fn address_of(files: &PublishedFiles) -> FileAddress {
    let PublishedFile::Managed { address, .. } = files.values().next().unwrap() else {
        panic!("managed receipt")
    };
    address.clone()
}
pub(super) fn read_member(
    disk: &DiskFileStore,
    access: &FileAccess<'_>,
    address: FileAddress,
    member: &str,
) -> Vec<u8> {
    let mut bytes = Vec::new();
    disk.download(
        access,
        &FileSelection {
            address,
            member: path(member),
        },
        &mut bytes,
    )
    .unwrap();
    let temp = tempdir();
    unpack(&mut transfer(&bytes), &temp.path().join("out")).unwrap();
    std::fs::read(temp.path().join("out")).unwrap()
}

#[test]
fn request_and_final_capture_distinct_complete_trees_and_replay_after_workspace_cleanup() {
    let temp = tempdir();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(workspace.join("report/empty")).unwrap();
    std::fs::write(workspace.join("report/data"), b"before").unwrap();
    let disk = store(temp.path());
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let (_sender, signal) = tokio::sync::watch::channel(false);
    let cancellation = DriverCancellation::new(signal);
    let request_owner = FilePublicationOwner::Request {
        run_id: pin().run_id,
        request: operation("question"),
    };
    let first = disk
        .capture_publication(
            &access,
            &workspace,
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: Some(pin().run_id),
                owner: request_owner.clone(),
                paths: paths(),
                inputs: Vec::new(),
                now: now(1),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            },
        )
        .unwrap();
    std::fs::write(workspace.join("report/data"), b"after").unwrap();
    let final_owner = FilePublicationOwner::Final {
        run_id: pin().run_id,
    };
    let last = disk
        .capture_publication(
            &access,
            &workspace,
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: Some(pin().run_id),
                owner: final_owner,
                paths: paths(),
                inputs: Vec::new(),
                now: now(2),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            },
        )
        .unwrap();
    assert_eq!(
        read_member(&disk, &access, address_of(&first), "data"),
        b"before"
    );
    assert_eq!(
        read_member(&disk, &access, address_of(&last), "data"),
        b"after"
    );
    let entries = disk
        .list_members(
            &access,
            &FileSelection {
                address: address_of(&first),
                member: path(""),
            },
        )
        .unwrap();
    assert!(entries.iter().any(|entry| entry.path == path("empty")));
    assert!(address_of(&first).path.as_str().ends_with("/report/report"));
    std::fs::remove_dir_all(&workspace).unwrap();
    drop(disk);
    let disk = store(temp.path());
    // Models a controller crash after storage commit and before its ledger append.
    assert_eq!(
        disk.capture_publication(
            &access,
            &workspace,
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: Some(pin().run_id),
                owner: request_owner,
                paths: paths(),
                inputs: Vec::new(),
                now: now(3),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            }
        )
        .unwrap(),
        first
    );
    assert_eq!(
        disk.list(
            &access,
            FileScope::Run {
                run_id: pin().run_id
            },
            &path("")
        )
        .unwrap()
        .len(),
        2
    );
}

#[tokio::test]
async fn local_publication_refuses_redirection_of_the_recorded_working_root() {
    let temp = tempdir();
    let workspace = temp.path().join("working");
    let sibling = temp.path().join("sibling");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    std::fs::write(workspace.join("report"), b"inside").unwrap();
    std::fs::write(sibling.join("report"), b"outside").unwrap();
    let publisher = LocalFilePublisher {
        workspace: workspace.clone(),
        inputs: None,
    };
    let (_sender, signal) = tokio::sync::watch::channel(false);
    let publication = || crate::native_v2_files::publication::FilePublication {
        public_run_id: None,
        owner: FilePublicationOwner::Final {
            run_id: pin().run_id,
        },
        paths: paths(),
        inputs: Vec::new(),
        now: now(1),
        cancellation: DriverCancellation::new(signal.clone()),
        preflight: Arc::new(|_| Ok(())),
    };
    let files = publisher.publish(publication()).await.unwrap();
    std::fs::rename(&workspace, temp.path().join("original")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&sibling, &workspace).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&workspace)
            .arg(&sibling)
            .output()
            .unwrap()
            .status
            .success()
    );
    let error = publisher.publish(publication()).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("artifacts.report path \"report\"")
    );
    let mut bytes = Vec::new();
    assert!(open_local_publication(files.values().next().unwrap(), &mut bytes).is_err());
    assert!(bytes.is_empty());
    #[cfg(unix)]
    std::fs::remove_file(&workspace).unwrap();
    #[cfg(windows)]
    std::fs::remove_dir(&workspace).unwrap();
    assert_eq!(std::fs::read(sibling.join("report")).unwrap(), b"outside");
}

#[cfg(target_os = "linux")]
#[test]
fn local_reference_open_never_rebases_confinement_during_root_exchange() {
    use std::os::unix::ffi::OsStrExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    let temp = tempdir();
    let workspace = temp.path().join("working");
    let sibling = temp.path().join("sibling");
    let redirect = temp.path().join("redirect");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    std::fs::write(workspace.join("report"), b"inside").unwrap();
    let sentinel = b"OUTSIDE_RECORDED_WORKING_ROOT_SENTINEL";
    std::fs::write(sibling.join("report"), sentinel).unwrap();
    std::os::unix::fs::symlink(&sibling, &redirect).unwrap();
    let reference = PublishedFile::Local {
        root: workspace.to_str().unwrap().to_owned(),
        path: "report".to_owned(),
    };
    open_local_publication(&reference, &mut Vec::new()).unwrap();
    let first = std::ffi::CString::new(workspace.as_os_str().as_bytes()).unwrap();
    let second = std::ffi::CString::new(redirect.as_os_str().as_bytes()).unwrap();
    let exchange = move || {
        assert_eq!(
            unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    libc::AT_FDCWD,
                    first.as_ptr(),
                    libc::AT_FDCWD,
                    second.as_ptr(),
                    libc::RENAME_EXCHANGE,
                )
            },
            0
        );
    };
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let swapping = std::thread::spawn(move || {
        while !stopping.load(Ordering::Relaxed) {
            exchange();
            std::thread::yield_now();
        }
    });
    let mut escaped = false;
    for _ in 0..2000 {
        let mut bytes = Vec::new();
        let _ = open_local_publication(&reference, &mut bytes);
        escaped |= bytes.windows(sentinel.len()).any(|bytes| bytes == sentinel);
        if escaped {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    swapping.join().unwrap();
    assert!(!escaped, "a live reference read outside the recorded root");
}

#[test]
fn retention_is_explicit_and_pins_outlive_atomic_publication_cleanup() {
    const DAYS_60: u64 = 60 * 24 * 60 * 60 * 1000;
    let temp = tempdir();
    std::fs::create_dir(temp.path().join("report")).unwrap();
    std::fs::write(temp.path().join("report/data"), b"retained").unwrap();
    let disk = store(temp.path());
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let (_sender, signal) = tokio::sync::watch::channel(false);
    let cancellation = DriverCancellation::new(signal);
    let owner = FilePublicationOwner::Final {
        run_id: pin().run_id,
    };
    let files = disk
        .capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner: owner.clone(),
                paths: paths(),
                inputs: Vec::new(),
                now: now(1),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            },
        )
        .unwrap();
    assert_eq!(
        disk.cleanup_publications(
            &access,
            &crate::native_v2_files::FileRetention {
                candidates: &disk
                    .select_publications(&access, now(99999999999), true)
                    .unwrap(),
                now: now(DAYS_60),
                all: false,
                protected: &Default::default()
            }
        )
        .unwrap(),
        0
    );
    drop(disk);
    let disk = store(temp.path()); // Startup and reads do not expire the publication.
    let address = address_of(&files);
    assert_eq!(
        read_member(&disk, &access, address.clone(), "data"),
        b"retained"
    );
    let pin = disk
        .pin(
            &access,
            &FilePinRequest {
                pin: FilePin {
                    run_id: RunId::new("accepted-input"),
                    operation: operation("member"),
                },
                source: FileSelection {
                    address: address.clone(),
                    member: path("data"),
                },
            },
        )
        .unwrap();
    assert_eq!(
        disk.cleanup_publications(
            &access,
            &crate::native_v2_files::FileRetention {
                candidates: &disk
                    .select_publications(&access, now(99999999999), true)
                    .unwrap(),
                now: now(DAYS_60 + 1),
                all: false,
                protected: &Default::default()
            }
        )
        .unwrap(),
        1
    );
    assert!(
        disk.download(
            &access,
            &FileSelection {
                address,
                member: path("")
            },
            &mut Vec::new()
        )
        .is_err()
    );
    assert!(
        disk.capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner,
                paths: paths(),
                inputs: Vec::new(),
                now: now(DAYS_60 + 2),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            }
        )
        .is_err()
    );
    disk.materialize(&access, &pin, &temp.path().join("accepted"))
        .unwrap();
    assert_eq!(
        std::fs::read(temp.path().join("accepted")).unwrap(),
        b"retained"
    );
    assert_eq!(
        disk.cleanup_publications(
            &access,
            &crate::native_v2_files::FileRetention {
                candidates: &disk
                    .select_publications(&access, now(99999999999), true)
                    .unwrap(),
                now: now(DAYS_60 + 1),
                all: true,
                protected: &Default::default()
            }
        )
        .unwrap(),
        0
    );
}

#[test]
fn required_set_failure_and_cancellation_publish_no_partial_names() {
    let temp = tempdir();
    std::fs::write(temp.path().join("report"), b"one").unwrap();
    let disk = store(temp.path());
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let (sender, signal) = tokio::sync::watch::channel(false);
    let cancellation = DriverCancellation::new(signal);
    let owner = FilePublicationOwner::Final {
        run_id: pin().run_id,
    };
    let mut selected = paths();
    selected.insert(FieldName::new("missing").unwrap(), "gone".to_owned());
    let error = disk
        .capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner: owner.clone(),
                paths: selected.clone(),
                inputs: Vec::new(),
                now: now(1),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            },
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("artifacts.missing path \"gone\"")
    );
    sender.send_replace(true);
    assert_eq!(
        disk.capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner: owner.clone(),
                paths: paths(),
                inputs: Vec::new(),
                now: now(1),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            }
        )
        .unwrap_err()
        .kind(),
        std::io::ErrorKind::Interrupted
    );
    assert!(
        disk.list(
            &access,
            FileScope::Run {
                run_id: pin().run_id
            },
            &path("")
        )
        .unwrap()
        .is_empty()
    );
    sender.send_replace(false);
    assert!(
        disk.capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner,
                paths: paths(),
                inputs: Vec::new(),
                now: now(1),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            }
        )
        .is_ok()
    );
}

#[tokio::test]
async fn local_references_remain_live_confined_and_outside_managed_storage() {
    let temp = tempdir();
    let workspace = temp.path().join("working");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::write(workspace.join("report"), b"old").unwrap();
    std::fs::write(temp.path().join("sibling"), b"private").unwrap();
    let publisher = LocalFilePublisher {
        workspace: workspace.clone(),
        inputs: None,
    };
    let (_sender, signal) = tokio::sync::watch::channel(false);
    let cancellation = DriverCancellation::new(signal);
    let request = publisher
        .publish(crate::native_v2_files::publication::FilePublication {
            public_run_id: None,
            owner: FilePublicationOwner::Request {
                run_id: pin().run_id,
                request: operation("question"),
            },
            paths: paths(),
            inputs: Vec::new(),
            now: now(1),
            cancellation: cancellation.clone(),
            preflight: Arc::new(|_| Ok(())),
        })
        .await
        .unwrap();
    let final_files = publisher
        .publish(crate::native_v2_files::publication::FilePublication {
            public_run_id: None,
            owner: FilePublicationOwner::Final {
                run_id: pin().run_id,
            },
            paths: paths(),
            inputs: Vec::new(),
            now: now(2),
            cancellation: cancellation.clone(),
            preflight: Arc::new(|_| Ok(())),
        })
        .await
        .unwrap();
    assert_eq!(request, final_files);
    let reference = request.values().next().unwrap();
    std::fs::write(workspace.join("report"), b"current").unwrap();
    let mut bytes = Vec::new();
    open_local_publication(reference, &mut bytes).unwrap();
    unpack(&mut transfer(&bytes), &temp.path().join("download")).unwrap();
    assert_eq!(
        std::fs::read(temp.path().join("download")).unwrap(),
        b"current"
    );
    let root = publisher
        .publish(crate::native_v2_files::publication::FilePublication {
            public_run_id: None,
            owner: FilePublicationOwner::Final {
                run_id: pin().run_id,
            },
            paths: BTreeMap::from([(
                FieldName::new("root").unwrap(),
                workspace.to_str().unwrap().to_owned(),
            )]),
            inputs: Vec::new(),
            now: now(2),
            cancellation: cancellation.clone(),
            preflight: Arc::new(|_| Ok(())),
        })
        .await
        .unwrap();
    let mut bytes = Vec::new();
    open_local_publication(root.values().next().unwrap(), &mut bytes).unwrap();
    unpack(&mut transfer(&bytes), &temp.path().join("whole-root")).unwrap();
    assert_eq!(
        std::fs::read(temp.path().join("whole-root/report")).unwrap(),
        b"current"
    );
    std::fs::remove_file(workspace.join("report")).unwrap();
    assert!(open_local_publication(reference, &mut Vec::new()).is_err());
    let sibling = BTreeMap::from([(FieldName::new("bad").unwrap(), "../sibling".to_owned())]);
    assert!(
        publisher
            .publish(crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner: FilePublicationOwner::Final {
                    run_id: pin().run_id
                },
                paths: sibling,
                inputs: Vec::new(),
                now: now(3),
                cancellation,
                preflight: Arc::new(|_| Ok(())),
            })
            .await
            .is_err()
    );
    assert!(!temp.path().join("store").exists());
}

struct PublicationAuthority;
impl FileAuthorizer for PublicationAuthority {
    fn authorize(&self, request: FileAuthorization<'_>) -> Result<String> {
        Ok(match &request.selection.address.scope {
            FileScope::Run { run_id } => run_id.as_str().to_owned(),
            _ => "library".to_owned(),
        })
    }
    fn authorize_publication(
        &self,
        request: FileAuthorization<'_>,
        owner: &FilePublicationOwner,
    ) -> Result<()> {
        let principal = request.access.identity.principal().as_str();
        if principal == "writer"
            || matches!(
                (owner, principal),
                (FilePublicationOwner::Request { .. }, "request-reader")
                    | (FilePublicationOwner::Final { .. }, "run-reader")
            )
        {
            Ok(())
        } else {
            Err(denied())
        }
    }
}
#[test]
fn request_and_final_access_are_independent_and_cleanup_preserves_pending_work() {
    let temp = tempdir();
    std::fs::write(temp.path().join("report"), "private").unwrap();
    let disk = DiskFileStore::open(
        temp.path().join("store"),
        "target-one".to_owned(),
        Arc::new(PublicationAuthority),
    )
    .unwrap();
    let writer = identity("writer");
    let access = FileAccess {
        target: "target-one",
        identity: &writer,
    };
    let (_sender, signal) = tokio::sync::watch::channel(false);
    let cancellation = DriverCancellation::new(signal);
    let request = disk
        .capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner: FilePublicationOwner::Request {
                    run_id: pin().run_id,
                    request: operation("request"),
                },
                paths: paths(),
                inputs: Vec::new(),
                now: now(1),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            },
        )
        .unwrap();
    let final_files = disk
        .capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner: FilePublicationOwner::Final {
                    run_id: RunId::new("final-run"),
                },
                paths: paths(),
                inputs: Vec::new(),
                now: now(2),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            },
        )
        .unwrap();
    for (principal, allowed, denied_files) in [
        ("request-reader", &request, &final_files),
        ("run-reader", &final_files, &request),
    ] {
        let reader = identity(principal);
        let reader = FileAccess {
            target: "target-one",
            identity: &reader,
        };
        assert_eq!(
            read_member(&disk, &reader, address_of(allowed), ""),
            b"private"
        );
        assert!(
            disk.download(
                &reader,
                &FileSelection {
                    address: address_of(denied_files),
                    member: path("")
                },
                &mut Vec::new()
            )
            .is_err()
        );
        assert!(
            disk.list(&reader, address_of(denied_files).scope, &path(""))
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        disk.cleanup_publications(
            &access,
            &crate::native_v2_files::FileRetention {
                candidates: &disk
                    .select_publications(&access, now(99999999999), true)
                    .unwrap(),
                now: now(3),
                all: true,
                protected: &[pin().run_id].into_iter().collect()
            }
        )
        .unwrap(),
        1
    );
    assert_eq!(
        read_member(&disk, &access, address_of(&request), ""),
        b"private"
    );
    assert_eq!(
        disk.cleanup_publications(
            &access,
            &crate::native_v2_files::FileRetention {
                candidates: &disk
                    .select_publications(&access, now(99999999999), true)
                    .unwrap(),
                now: now(4),
                all: true,
                protected: &Default::default()
            }
        )
        .unwrap(),
        1
    );
}

struct InterruptTransfer {
    fail: std::sync::atomic::AtomicBool,
    cancel: std::sync::atomic::AtomicBool,
    cancellation: tokio::sync::watch::Sender<bool>,
}
struct RemoveAfterFirstCapture(std::path::PathBuf);
impl FileAuthorizer for RemoveAfterFirstCapture {
    fn authorize(&self, request: FileAuthorization<'_>) -> Result<String> {
        if request.action == FileAction::Publish
            && request.selection.address.path.as_str().contains("/first/")
            && request.selection.member.as_str() == "file"
            && self.0.exists()
        {
            std::fs::remove_dir_all(&self.0)?;
        }
        Ok("partition".to_owned())
    }
}
impl FileAuthorizer for InterruptTransfer {
    fn authorize(&self, request: FileAuthorization<'_>) -> Result<String> {
        if request.action == FileAction::Publish
            && request.selection.address.path.as_str().contains("/second/")
            && request.selection.member.as_str() == "file"
        {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "transfer interrupted",
                ));
            }
            if self.cancel.load(std::sync::atomic::Ordering::SeqCst) {
                self.cancellation.send_replace(true);
            }
        }
        Ok("partition".to_owned())
    }
}
#[test]
fn interrupted_second_tree_never_exposes_the_first_and_the_same_identity_can_retry() {
    let temp = tempdir();
    std::fs::create_dir_all(temp.path().join("report")).unwrap();
    std::fs::write(temp.path().join("report/file"), "complete").unwrap();
    let (sender, signal) = tokio::sync::watch::channel(false);
    let cancellation = DriverCancellation::new(signal);
    let authorization = Arc::new(InterruptTransfer {
        fail: true.into(),
        cancel: false.into(),
        cancellation: sender,
    });
    let disk = DiskFileStore::open(
        temp.path().join("store"),
        "target-one".to_owned(),
        authorization.clone(),
    )
    .unwrap();
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let retained = bytes(b"accepted input");
    replace(&disk, &access, &retained, "retained");
    disk.pin(
        &access,
        &FilePinRequest {
            pin: pin(),
            source: selection(),
        },
    )
    .unwrap();
    disk.remove(&access, &address()).unwrap();
    let objects = || {
        std::fs::read_dir(temp.path().join("store/objects"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let retained_objects = objects();
    assert_eq!(retained_objects.len(), 1);
    let committed = std::fs::read(temp.path().join("store/catalog.json")).unwrap();
    let selected: BTreeMap<FieldName, String> = [
        (FieldName::new("first").unwrap(), "report".to_owned()),
        (FieldName::new("second").unwrap(), "report".to_owned()),
    ]
    .into_iter()
    .collect();
    let owner = FilePublicationOwner::Final {
        run_id: pin().run_id,
    };
    for _ in 0..2 {
        assert_eq!(
            disk.capture_publication(
                &access,
                temp.path(),
                &crate::native_v2_files::publication::FilePublication {
                    public_run_id: None,
                    owner: owner.clone(),
                    paths: selected.clone(),
                    inputs: Vec::new(),
                    now: now(1),
                    cancellation: cancellation.clone(),
                    preflight: Arc::new(|_| Ok(())),
                }
            )
            .unwrap_err()
            .kind(),
            std::io::ErrorKind::ConnectionReset
        );
        assert_eq!(objects(), retained_objects);
        assert_eq!(
            std::fs::read(temp.path().join("store/catalog.json")).unwrap(),
            committed
        );
    }
    assert!(
        disk.list(
            &access,
            FileScope::Run {
                run_id: pin().run_id
            },
            &path("")
        )
        .unwrap()
        .is_empty()
    );
    authorization
        .fail
        .store(false, std::sync::atomic::Ordering::SeqCst);
    authorization
        .cancel
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        disk.capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner: owner.clone(),
                paths: selected.clone(),
                inputs: Vec::new(),
                now: now(2),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            }
        )
        .unwrap_err()
        .kind(),
        std::io::ErrorKind::Interrupted
    );
    assert_eq!(objects(), retained_objects);
    assert_eq!(
        std::fs::read(temp.path().join("store/catalog.json")).unwrap(),
        committed
    );
    authorization
        .cancel
        .store(false, std::sync::atomic::Ordering::SeqCst);
    authorization.cancellation.send_replace(false);
    assert_eq!(
        disk.capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner,
                paths: selected.clone(),
                inputs: Vec::new(),
                now: now(2),
                cancellation: cancellation.clone(),
                preflight: Arc::new(|_| Ok(())),
            }
        )
        .unwrap()
        .len(),
        2
    );
    assert_eq!(objects().len(), 3);
    let mut pinned = Vec::new();
    disk.read_pin(&access, &pin(), &mut pinned).unwrap();
    assert_eq!(pinned, retained);
    // All paths passed the initial set check. Removing the second source just before packing
    // still identifies its authored field/path and cannot expose the already transferred first.
    let disk = DiskFileStore::open(
        temp.path().join("race-store"),
        "target-one".to_owned(),
        Arc::new(RemoveAfterFirstCapture(temp.path().join("report"))),
    )
    .unwrap();
    let error = disk
        .capture_publication(
            &access,
            temp.path(),
            &crate::native_v2_files::publication::FilePublication {
                public_run_id: None,
                owner: FilePublicationOwner::Final {
                    run_id: pin().run_id,
                },
                paths: selected,
                inputs: Vec::new(),
                now: now(3),
                cancellation,
                preflight: Arc::new(|_| Ok(())),
            },
        )
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(
        std::fs::read_dir(temp.path().join("race-store/objects"))
            .unwrap()
            .count(),
        0
    );
    assert!(
        error
            .to_string()
            .contains("artifacts.second path \"report\"")
    );
    assert!(
        disk.list(
            &access,
            FileScope::Run {
                run_id: pin().run_id
            },
            &path("")
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn v5_same_name_publications_keep_distinct_frozen_bytes_under_one_run() {
    let temp = tempdir();
    let workspace = temp.path().join("working");
    std::fs::create_dir_all(workspace.join("report")).unwrap();
    let disk = store(temp.path());
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let public = RunId::new("0199f33f-3b44-7d21-9000-000000000031");
    let (_stop, signal) = tokio::sync::watch::channel(false);
    let capture = |owner: &str, at| crate::native_v2_files::publication::FilePublication {
        public_run_id: Some(public.clone()),
        owner: FilePublicationOwner::Final {
            run_id: RunId::new(owner),
        },
        paths: paths(),
        inputs: Vec::new(),
        now: now(at),
        cancellation: DriverCancellation::new(signal.clone()),
        preflight: Arc::new(|_| Ok(())),
    };
    let first_owner = "0199f33f-3b44-7d21-9000-000000000032";
    let second_owner = "0199f33f-3b44-7d21-9000-000000000033";
    std::fs::write(workspace.join("report/data"), b"first capture").unwrap();
    let a = disk
        .capture_publication(&access, &workspace, &capture(first_owner, 1))
        .unwrap();
    std::fs::write(workspace.join("report/data"), b"second capture").unwrap();
    let b = disk
        .capture_publication(&access, &workspace, &capture(second_owner, 2))
        .unwrap();
    assert_ne!(address_of(&a), address_of(&b));
    for files in [&a, &b] {
        let address = address_of(files);
        assert_eq!(
            address.scope,
            FileScope::Run {
                run_id: public.clone()
            }
        );
        let encoded = serde_json::to_string(files).unwrap();
        assert!(!encoded.contains(first_owner) && !encoded.contains(second_owner));
        assert!(address.path.as_str().ends_with("/final/report/report"));
    }
    assert_eq!(
        disk.capture_publication(&access, &workspace, &capture(first_owner, 3))
            .unwrap(),
        a
    );
    let mut retarget = capture(first_owner, 4);
    retarget.public_run_id = Some(RunId::new("foreign-run"));
    assert!(
        disk.capture_publication(&access, &workspace, &retarget)
            .is_err()
    );
    std::fs::remove_dir_all(&workspace).unwrap();
    drop(disk);
    let disk = store(temp.path());
    assert_eq!(
        read_member(&disk, &access, address_of(&a), "data"),
        b"first capture"
    );
    assert_eq!(
        read_member(&disk, &access, address_of(&b), "data"),
        b"second capture"
    );
    assert_eq!(
        disk.list(&access, FileScope::Run { run_id: public }, &path(""))
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn legacy_receipts_reissue_under_verified_root_without_aliasing_or_resurrecting_bytes() {
    let temp = tempdir();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(workspace.join("report")).unwrap();
    let disk = store(temp.path());
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let root = RunId::new("01900000-0000-7000-8000-000000000001");
    let child = RunId::new("01900000-0000-7000-8000-000000000002");
    let (_sender, signal) = tokio::sync::watch::channel(false);
    let mut receipts = Vec::new();
    for (owner, bytes) in [(&root, b"first".as_slice()), (&child, b"second".as_slice())] {
        std::fs::write(workspace.join("report/data"), bytes).unwrap();
        receipts.push(address_of(
            &disk
                .capture_publication(
                    &access,
                    &workspace,
                    &crate::native_v2_files::publication::FilePublication {
                        public_run_id: None,
                        owner: FilePublicationOwner::Final {
                            run_id: owner.clone(),
                        },
                        paths: paths(),
                        inputs: Vec::new(),
                        now: now(1),
                        cancellation: DriverCancellation::new(signal.clone()),
                        preflight: Arc::new(|_| Ok(())),
                    },
                )
                .unwrap(),
        ));
    }
    // Bare legacy owners never enumerate retained files. Only the host may bind proven lineage.
    assert!(
        disk.list(
            &access,
            FileScope::Run {
                run_id: child.clone()
            },
            &path("")
        )
        .unwrap()
        .is_empty()
    );
    disk.bind_public_run(&root, &[root.clone(), child.clone()])
        .unwrap();
    let listed = disk
        .list(
            &access,
            FileScope::Run {
                run_id: root.clone(),
            },
            &path(""),
        )
        .unwrap();
    assert_eq!(listed.len(), 2);
    assert!(
        disk.list(
            &access,
            FileScope::Run {
                run_id: child.clone()
            },
            &path("")
        )
        .unwrap()
        .is_empty()
    );
    let canonical: Vec<_> = receipts
        .iter()
        .map(|old| crate::native_v2_files::publication::canonical_address(&root, old))
        .collect();
    let digest_only: Vec<_> = canonical
        .iter()
        .map(|address| FileAddress {
            scope: address.scope.clone(),
            path: path(address.path.as_str().strip_suffix("/report").unwrap()),
        })
        .collect();
    assert_ne!(canonical[0], canonical[1]);
    for (index, bytes) in [b"first".as_slice(), b"second".as_slice()]
        .iter()
        .enumerate()
    {
        assert!(listed.contains(&canonical[index]));
        let seed = FileSelection {
            address: canonical[index].clone(),
            member: path(""),
        };
        assert_eq!(
            openengine_cluster_protocol::seed_name(&seed).unwrap(),
            "report"
        );
        assert_eq!(
            read_member(&disk, &access, canonical[index].clone(), "data"),
            *bytes
        );
        assert_eq!(
            read_member(&disk, &access, receipts[index].clone(), "data"),
            *bytes
        );
        assert_eq!(
            read_member(&disk, &access, digest_only[index].clone(), "data"),
            *bytes
        );
    }
    assert!(
        !serde_json::to_string(&listed)
            .unwrap()
            .contains(child.as_str())
    );
    let other = super::identity("other");
    let wrong = FileAccess {
        target: "target-one",
        identity: &other,
    };
    for address in [&canonical[0], &digest_only[0]] {
        assert!(
            disk.list_members(
                &wrong,
                &FileSelection {
                    address: address.clone(),
                    member: path("data"),
                }
            )
            .is_err()
        );
    }
    assert!(
        disk.bind_public_run(&RunId::new("foreign"), &[RunId::new("foreign"), child])
            .is_err()
    );
    disk.release_publication(&access, &receipts[0]).unwrap();
    for address in [&canonical[0], &digest_only[0]] {
        assert!(
            disk.list_members(
                &access,
                &FileSelection {
                    address: address.clone(),
                    member: path("data"),
                }
            )
            .is_err()
        );
    }
    assert_eq!(
        read_member(&disk, &access, canonical[1].clone(), "data"),
        b"second"
    );
    drop(disk);
    let disk = store(temp.path());
    assert_eq!(
        read_member(&disk, &access, canonical[1].clone(), "data"),
        b"second"
    );
}

#[test]
fn v5_publication_evidence_does_not_complete_legacy_attachment_binding() {
    let temp = tempdir();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(workspace.join("report")).unwrap();
    let disk = store(temp.path());
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let root = RunId::new("01900000-0000-7000-8000-000000000001");
    let child = RunId::new("01900000-0000-7000-8000-000000000002");
    let (_, signal) = tokio::sync::watch::channel(false);
    let mut receipts = Vec::new();
    for (owner, public, bytes) in [
        (
            FilePublicationOwner::Request {
                run_id: root.clone(),
                request: IdempotencyKey::new("question").unwrap(),
            },
            None,
            b"legacy".as_slice(),
        ),
        (
            FilePublicationOwner::Final {
                run_id: child.clone(),
            },
            Some(root.clone()),
            b"v5".as_slice(),
        ),
    ] {
        std::fs::write(workspace.join("report/data"), bytes).unwrap();
        receipts.push(address_of(
            &disk
                .capture_publication(
                    &access,
                    &workspace,
                    &crate::native_v2_files::publication::FilePublication {
                        owner,
                        public_run_id: public,
                        paths: paths(),
                        inputs: Vec::new(),
                        now: now(1),
                        cancellation: DriverCancellation::new(signal.clone()),
                        preflight: Arc::new(|_| Ok(())),
                    },
                )
                .unwrap(),
        ));
    }
    assert!(disk.has_public_run(&root).unwrap());
    assert!(!disk.public_run_is_bound(&root).unwrap());
    disk.bind_public_run(&root, &[root.clone(), child]).unwrap();
    assert!(disk.public_run_is_bound(&root).unwrap());
    let canonical = crate::native_v2_files::publication::canonical_address(&root, &receipts[0]);
    let listed = disk
        .list(
            &access,
            FileScope::Run {
                run_id: root.clone(),
            },
            &path(""),
        )
        .unwrap();
    assert!(listed.contains(&canonical) && listed.contains(&receipts[1]));
    std::fs::remove_dir_all(&workspace).unwrap();
    drop(disk);
    let disk = store(temp.path());
    assert!(disk.public_run_is_bound(&root).unwrap());
    assert_eq!(
        read_member(&disk, &access, canonical.clone(), "data"),
        b"legacy"
    );
    assert_eq!(
        read_member(&disk, &access, receipts[0].clone(), "data"),
        b"legacy"
    );
    assert_eq!(
        read_member(&disk, &access, receipts[1].clone(), "data"),
        b"v5"
    );
    let other = super::identity("other");
    assert!(
        disk.list_members(
            &FileAccess {
                target: "target-one",
                identity: &other
            },
            &FileSelection {
                address: canonical.clone(),
                member: path("data")
            }
        )
        .is_err()
    );
    disk.release_publication(&access, &receipts[0]).unwrap();
    assert!(
        disk.list_members(
            &access,
            &FileSelection {
                address: canonical,
                member: path("data")
            }
        )
        .is_err()
    );
    assert_eq!(
        read_member(&disk, &access, receipts[1].clone(), "data"),
        b"v5"
    );
}
