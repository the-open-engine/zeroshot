use super::*;
use openengine_cluster_protocol::{MemoryExportRequest, MemoryExportScope};

fn export(path: &Path) -> openengine_cluster_protocol::MemoryExportResponse {
    export_memory(path, &Default::default()).unwrap()
}

fn repo_draft(id: &str, key: &str) -> LessonDraft {
    let mut result = draft(id);
    let LessonScope::Repository { repository, .. } = &mut result.scope else {
        unreachable!()
    };
    *repository = key.into();
    result
}

fn graph_draft(id: &str, repository: Option<&str>, hash: char) -> LessonDraft {
    let mut result = draft(id);
    result.scope = LessonScope::Graph {
        graph_hash: hash.to_string().repeat(64),
        node_id: "worker".into(),
        repository: repository.map(Into::into),
    };
    result
}

#[test]
fn export_all_filters_order_updates_deletions_and_opaque_identity() {
    let root = private_root();
    let path = root.path().join("lessons.sqlite3");
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    let keys = runtime::github_repository_keys("owner/repo").unwrap();
    store
        .apply_batch(&[
            create(repo_draft("z", &keys[0])),
            create(repo_draft("b", "repo:two")),
            create(graph_draft("q", Some(&keys[0]), 'a')),
            create(graph_draft("a", None, 'a')),
            create(graph_draft("c", Some("repo:two"), 'b')),
        ])
        .unwrap();
    let full = export(&path);
    assert_eq!(
        full.lessons
            .iter()
            .map(|l| l.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "c", "q", "z"]
    );
    assert!(
        full.lessons.iter().all(|l| l.repository.is_none()
            && l.created_at == l.updated_at
            && l.created_at.is_some())
    );
    let by_name = MemoryExportRequest {
        repository: Some("owner/repo".into()),
        ..Default::default()
    };
    let selected = export_memory(&path, &by_name).unwrap();
    assert_eq!(
        selected
            .lessons
            .iter()
            .map(|l| l.id.as_str())
            .collect::<Vec<_>>(),
        ["q", "z"]
    );
    assert!(
        selected
            .lessons
            .iter()
            .all(|l| l.repository.as_deref() == Some("owner/repo"))
    );
    let graph = MemoryExportRequest {
        repository_id: Some(keys[0].clone()),
        graph_hash: Some("a".repeat(64)),
        ..Default::default()
    };
    assert_eq!(export_memory(&path, &graph).unwrap().lessons[0].id, "q");
    let unqualified = MemoryExportRequest {
        graph_hash: Some("a".repeat(64)),
        ..Default::default()
    };
    assert_eq!(export_memory(&path, &unqualified).unwrap().lessons.len(), 2);
    let only_repo = MemoryExportRequest {
        scope: Some(MemoryExportScope::Repository),
        ..Default::default()
    };
    assert_eq!(export_memory(&path, &only_repo).unwrap().lessons.len(), 2);
    let absent = MemoryExportRequest {
        repository: Some("absent/repo".into()),
        ..Default::default()
    };
    assert!(export_memory(&path, &absent).unwrap().lessons.is_empty());
    let mut changed = repo_draft("z", &keys[0]);
    changed.title = "Quote \" and slash \\".into();
    store
        .apply_batch(&[
            LessonMutation::Upsert {
                expected_revision: Some(1),
                draft: Box::new(changed),
            },
            LessonMutation::Delete {
                id: "b".into(),
                expected_revision: 1,
            },
        ])
        .unwrap();
    let updated = export(&path);
    let z = updated.lessons.last().unwrap();
    assert_eq!(z.revision, 2);
    assert_eq!(z.created_at, full.lessons.last().unwrap().created_at);
    assert!(z.updated_at >= z.created_at);
    assert!(!updated.lessons.iter().any(|l| l.id == "b"));
    assert!(store.record("b").unwrap().unwrap().lesson.is_none());
    assert!(serde_json::to_string(&updated).unwrap().contains("\\\""));
}

#[test]
fn name_resolution_uses_both_namespaces_and_retains_tombstone_ambiguity_before_scope_filters() {
    for first in 0..2 {
        let root = private_root();
        let path = root.path().join("lessons.sqlite3");
        let mut store = ActiveMemoryStore::open(&path).unwrap();
        let keys = runtime::github_repository_keys("owner/repo").unwrap();
        let request = MemoryExportRequest {
            repository: Some("owner/repo".into()),
            ..Default::default()
        };
        store
            .apply_batch(&[create(repo_draft("a", &keys[first]))])
            .unwrap();
        assert_eq!(export_memory(&path, &request).unwrap().lessons.len(), 1);
        store
            .apply_batch(&[create(graph_draft("b", Some(&keys[1 - first]), 'b'))])
            .unwrap();
        store
            .apply_batch(&[LessonMutation::Delete {
                id: "b".into(),
                expected_revision: 1,
            }])
            .unwrap();
        let request = MemoryExportRequest {
            graph_hash: Some("a".repeat(64)),
            ..request
        };
        let error = export_memory(&path, &request).unwrap_err();
        assert!(matches!(error, ActiveMemoryError::AmbiguousRepository(_)));
        assert!(error.to_string().contains(&keys[0]) && error.to_string().contains(&keys[1]));
        assert!(!error.to_string().contains("lessons.sqlite3"));
        let exact = MemoryExportRequest {
            repository_id: Some(keys[first].clone()),
            ..Default::default()
        };
        assert_eq!(export_memory(&path, &exact).unwrap().lessons.len(), 1);
    }
}

fn legacy(path: &Path) {
    // Downgrade a fixture's layout, preserving the version-1 record format.
    let _ = ActiveMemoryStore::open(path).unwrap();
    let connection = rusqlite::Connection::open(path).unwrap();
    connection.execute_batch("DROP TRIGGER active_memory_timestamp_insert; DROP TRIGGER active_memory_timestamp_update;
        ALTER TABLE active_memory_records DROP COLUMN timestamp_revision;
        ALTER TABLE active_memory_records DROP COLUMN updated_at;
        ALTER TABLE active_memory_records DROP COLUMN created_at;
        PRAGMA user_version=1;").unwrap();
    let lesson = draft("legacy").into_lesson(4);
    connection.execute("INSERT INTO active_memory_records(id,revision,deleted,kind,repository,body) VALUES(?1,4,0,'repository',?2,?3)", rusqlite::params![lesson.id, "example/zeroshot", serde_json::to_string(&lesson).unwrap()]).unwrap();
    connection.execute_batch("INSERT INTO active_memory_records(id,revision,deleted,kind,repository) VALUES('retired',7,1,'repository','repo:old');
        UPDATE active_memory_meta SET generation=9;
        INSERT INTO active_memory_initializations(id,receipt) VALUES('init','[{\"id\":\"legacy\",\"revision\":4}]');").unwrap();
}

#[test]
fn legacy_read_then_atomic_migration_preserves_data_receipts_tombstones_and_generation() {
    let root = private_root();
    let path = root.path().join("lessons.sqlite3");
    legacy(&path);
    let before = std::fs::read(&path).unwrap();
    let old = export(&path);
    assert_eq!(old.lessons[0].created_at, None);
    assert_eq!(old.lessons[0].updated_at, None);
    assert_eq!(before, std::fs::read(&path).unwrap());
    let old_writer = rusqlite::Connection::open(&path).unwrap();
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    assert_eq!(export(&path), old);
    assert_eq!(store.snapshot(&repo_query()).unwrap().generation, 9);
    assert_eq!(
        store.initialization_receipt("init").unwrap().unwrap()[0].revision,
        4
    );
    assert_eq!(
        store.record("retired").unwrap().unwrap().version.revision,
        7
    );
    assert!(
        old_writer
            .execute(
                "UPDATE active_memory_records SET revision=5 WHERE id='legacy'",
                []
            )
            .is_err()
    );
    assert!(old_writer.execute("INSERT INTO active_memory_records(id,revision,deleted,kind,repository,body) VALUES('old-writer',1,0,'repository','repo:old','{}')", []).is_err());
    store
        .apply_batch(&[LessonMutation::Upsert {
            expected_revision: Some(4),
            draft: Box::new(draft("legacy")),
        }])
        .unwrap();
    let edited = export(&path).lessons.remove(0);
    assert_eq!(edited.created_at, None);
    assert!(edited.updated_at.is_some());
    assert_eq!(edited.revision, 5);
    let stable = export(&path);
    assert!(
        store
            .apply_batch(&[
                create(draft("new")),
                LessonMutation::Delete {
                    id: "legacy".into(),
                    expected_revision: 4
                }
            ])
            .is_err()
    );
    assert_eq!(export(&path), stable);
    assert_eq!(store.snapshot(&repo_query()).unwrap().generation, 10);
    store
        .apply_batch(&[LessonMutation::Delete {
            id: "legacy".into(),
            expected_revision: 5,
        }])
        .unwrap();
    assert!(export(&path).lessons.is_empty());
}

#[test]
fn missing_unsupported_corrupt_and_mismatched_records_are_explicit_without_changes() {
    let root = private_root();
    let missing = root.path().join("absent").join("lessons.sqlite3");
    assert!(export(&missing).lessons.is_empty());
    assert!(!missing.parent().unwrap().exists());
    let path = root.path().join("lessons.sqlite3");
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    store.apply_batch(&[create(draft("a"))]).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("PRAGMA user_version=99").unwrap();
    assert!(export_memory(&path, &Default::default()).is_err());
    connection.execute_batch("PRAGMA user_version=2; UPDATE active_memory_records SET repository='repo:wrong' WHERE id='a'").unwrap();
    let error = export_memory(&path, &Default::default()).unwrap_err();
    assert!(error.to_string().contains("disagree"));
    connection
        .execute_batch(
            "UPDATE active_memory_records SET body='{\"private\":\"ghp_SECRET\"}' WHERE id='a'",
        )
        .unwrap();
    let error = export_memory(&path, &Default::default()).unwrap_err();
    assert!(!error.to_string().contains("SECRET"));
}

#[cfg(unix)]
#[test]
fn readonly_checkpoint_and_live_wal_preserve_application_bytes_and_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let root = private_root();
    let directory = root.path().join("store");
    let path = directory.join("lessons.sqlite3");
    let mut writer = ActiveMemoryStore::open(&path).unwrap();
    writer.apply_batch(&[create(draft("wal"))]).unwrap();
    assert!(path.with_extension("sqlite3-wal").exists());
    let before_live = std::fs::read(&path).unwrap();
    assert_eq!(export(&path).lessons[0].id, "wal");
    assert_eq!(std::fs::read(&path).unwrap(), before_live);
    // Existing WAL/SHM allow read-only access without permission repair.
    for name in [
        &path,
        &path.with_extension("sqlite3-wal"),
        &path.with_extension("sqlite3-shm"),
    ] {
        std::fs::set_permissions(name, std::fs::Permissions::from_mode(0o400)).unwrap();
    }
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500)).unwrap();
    let readonly_live = export_memory(&path, &Default::default());
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(readonly_live.unwrap().lessons[0].id, "wal");
    for name in [
        &path,
        &path.with_extension("sqlite3-wal"),
        &path.with_extension("sqlite3-shm"),
    ] {
        std::fs::set_permissions(name, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    drop(writer);
    let before = std::fs::read(&path).unwrap();
    assert!(!path.with_extension("sqlite3-wal").exists());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = export_memory(&path, &Default::default());
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    // SQLite needs WAL coordination here. Refuse explicitly instead of using immutable=1,
    // repairing permissions, creating state elsewhere, or overlooking a concurrent writer.
    assert!(matches!(result, Err(ActiveMemoryError::Database(_))));
    assert!(!path.with_extension("sqlite3-wal").exists());
    assert!(!path.with_extension("sqlite3-shm").exists());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o400
    );
}

#[cfg(unix)]
#[test]
fn export_refuses_links_foreign_ownership_and_unsafe_wal_without_repair() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = private_root();
    let directory = root.path().join("store");
    let path = directory.join("lessons.sqlite3");
    let mut writer = ActiveMemoryStore::open(&path).unwrap();
    writer.apply_batch(&[create(draft("a"))]).unwrap();
    let link = root.path().join("link");
    symlink(&directory, &link).unwrap();
    assert!(matches!(
        export_memory(&link.join("lessons.sqlite3"), &Default::default()),
        Err(ActiveMemoryError::UnsafeStorage)
    ));
    let hard = directory.join("hard");
    std::fs::hard_link(&path, &hard).unwrap();
    assert!(matches!(
        export_memory(&path, &Default::default()),
        Err(ActiveMemoryError::UnsafeStorage)
    ));
    std::fs::remove_file(hard).unwrap();
    let wal = path.with_extension("sqlite3-wal");
    std::fs::set_permissions(&wal, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        export_memory(&path, &Default::default()),
        Err(ActiveMemoryError::UnsafeStorage)
    ));
    assert_eq!(
        std::fs::metadata(&wal).unwrap().permissions().mode() & 0o777,
        0o644
    );
    std::fs::set_permissions(&wal, std::fs::Permissions::from_mode(0o600)).unwrap();
    if unsafe { libc::geteuid() } == 0 {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::chown(name.as_ptr(), 12345, !0) }, 0);
        assert!(matches!(
            export_memory(&path, &Default::default()),
            Err(ActiveMemoryError::UnsafeStorage)
        ));
        assert_eq!(unsafe { libc::chown(name.as_ptr(), 0, !0) }, 0);
    }
}

#[test]
fn failed_timestamp_upgrade_rolls_back_all_schema_and_data_changes() {
    let root = private_root();
    let path = root.path().join("lessons.sqlite3");
    legacy(&path);
    let connection = rusqlite::Connection::open(&path).unwrap();
    // Simulate an unsupported partial layout: the second ALTER fails after the first succeeded.
    connection
        .execute_batch("ALTER TABLE active_memory_records ADD COLUMN updated_at INTEGER")
        .unwrap();
    let before: String = connection
        .query_row("SELECT group_concat(sql) FROM sqlite_schema", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(ActiveMemoryStore::open(&path).is_err());
    let after: String = connection
        .query_row("SELECT group_concat(sql) FROM sqlite_schema", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(before, after);
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        connection
            .query_row("SELECT generation FROM active_memory_meta", [], |r| r
                .get::<_, u64>(0))
            .unwrap(),
        9
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT revision FROM active_memory_records WHERE id='retired'",
                [],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        7
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT count(*) FROM active_memory_initializations",
                [],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
        1
    );
}

#[test]
fn export_checks_body_identity_revision_and_every_scope_column() {
    for change in [
        "id='different'",
        "revision=2,timestamp_revision=2",
        "kind='graph'",
        "repository='repo:different'",
        "graph_hash='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'",
        "node_id='different'",
    ] {
        let root = private_root();
        let path = root.path().join("lessons.sqlite3");
        let mut store = ActiveMemoryStore::open(&path).unwrap();
        store.apply_batch(&[create(draft("a"))]).unwrap();
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute_batch(&format!("UPDATE active_memory_records SET {change}"))
            .unwrap();
        let error = export_memory(&path, &Default::default()).unwrap_err();
        assert!(error.to_string().contains("disagree"), "{change}: {error}");
    }
}

#[test]
fn export_refuses_overflow_instead_of_returning_a_partial_snapshot() {
    let root = private_root();
    let path = root.path().join("lessons.sqlite3");
    let _store = ActiveMemoryStore::open(&path).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute(
        "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?1)
         INSERT INTO active_memory_records(id,revision,deleted,kind,repository,body,timestamp_revision)
         SELECT 'lesson-' || n,1,0,'repository','repo:one','{}',1 FROM ids",
        [MAX_LESSONS + 1],
    ).unwrap();
    assert!(matches!(
        export_memory(&path, &Default::default()),
        Err(ActiveMemoryError::Capacity)
    ));
}

#[cfg(windows)]
#[test]
fn export_validates_windows_acls_without_repairing_them() {
    fn sddl(path: &Path) -> Vec<u8> {
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "$ErrorActionPreference='Stop'; (Get-Acl -LiteralPath $env:ZS_MEMORY_ACL_PATH).Sddl"])
            .env("ZS_MEMORY_ACL_PATH", path)
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }
    let root = private_root();
    let path = root.path().join("lessons.sqlite3");
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    store.apply_batch(&[create(draft("a"))]).unwrap();
    let before = sddl(&path);
    let parent_before = sddl(root.path());
    assert_eq!(export(&path).lessons.len(), 1);
    assert_eq!(sddl(&path), before);
    assert_eq!(sddl(root.path()), parent_before);
    // An extra Everyone read grant makes the file unsafe, though still readable by this user.
    let output = std::process::Command::new("icacls.exe")
        .arg(&path)
        .args(["/grant", "*S-1-1-0:(R)"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let unsafe_acl = sddl(&path);
    assert_ne!(unsafe_acl, before);
    assert!(matches!(
        export_memory(&path, &Default::default()),
        Err(ActiveMemoryError::UnsafeStorage)
    ));
    assert_eq!(sddl(&path), unsafe_acl);
    assert_eq!(sddl(root.path()), parent_before);
}
