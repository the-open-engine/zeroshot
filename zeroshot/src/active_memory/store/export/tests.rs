use super::*;
use crate::active_memory::{LessonDraft, LessonEvidence, LessonMutation, LessonScope};

#[test]
fn sidecar_removal_at_last_writer_close_is_rechecked() {
    for extension in ["sqlite3-wal", "sqlite3-shm"] {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let path = root.path().join("memory").join("lessons.sqlite3");
        let mut writer = Some(ActiveMemoryStore::open(&path).unwrap());
        let sidecar = path.with_extension(extension);
        let mut opens = 0;
        check_readonly_sidecar(&sidecar, |name| {
            opens += 1;
            // The metadata check saw the live sidecar; SQLite removes it before open.
            drop(writer.take().unwrap());
            assert!(!name.exists());
            crate::execution::platform::open_readonly_file(name)
        })
        .unwrap();
        assert_eq!(opens, 1);
        let before = fs::read(&path).unwrap();
        assert!(
            export_memory(&path, &Default::default())
                .unwrap()
                .lessons
                .is_empty()
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn sidecar_retry_validates_a_recreated_private_file() {
    use crate::execution::platform::{FileAccess, open_readonly_file, private_file};
    for suffix in ["-wal", "-shm", "-journal"] {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let path = root.path().join(format!("lessons.sqlite3{suffix}"));
        drop(private_file(&path, FileAccess::CreateNew).unwrap());
        let mut opens = 0;
        check_readonly_sidecar(&path, |name| {
            opens += 1;
            if opens == 1 {
                fs::remove_file(name).unwrap();
                let missing = open_readonly_file(name);
                drop(private_file(name, FileAccess::CreateNew).unwrap());
                missing
            } else {
                open_readonly_file(name)
            }
        })
        .unwrap();
        assert_eq!(opens, 2);
        assert_eq!(fs::read(&path).unwrap(), b"");
    }
}

#[cfg(unix)]
#[test]
fn sidecar_retry_rejects_replacement_links_and_public_permissions_without_repair() {
    use crate::execution::platform::{FileAccess, open_readonly_file, private_file};
    use std::os::unix::fs::{PermissionsExt, symlink};
    for replacement in ["symlink", "hardlink", "public"] {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let path = root.path().join("lessons.sqlite3-wal");
        let target = root.path().join("target");
        drop(private_file(&path, FileAccess::CreateNew).unwrap());
        drop(private_file(&target, FileAccess::CreateNew).unwrap());
        let mut opens = 0;
        let result = check_readonly_sidecar(&path, |name| {
            opens += 1;
            fs::remove_file(name).unwrap();
            let missing = open_readonly_file(name);
            match replacement {
                "symlink" => symlink(&target, name).unwrap(),
                "hardlink" => fs::hard_link(&target, name).unwrap(),
                "public" => {
                    fs::write(name, b"").unwrap();
                    fs::set_permissions(name, fs::Permissions::from_mode(0o644)).unwrap();
                }
                _ => unreachable!(),
            }
            missing
        });
        assert!(matches!(result, Err(ActiveMemoryError::UnsafeStorage)));
        assert_eq!(opens, 1);
        if replacement == "public" {
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o644
            );
        }
        assert_eq!(fs::read(&target).unwrap(), b"");
    }
}

#[test]
fn sidecar_retry_is_bounded_and_only_handles_not_found() {
    use crate::execution::platform::{FileAccess, private_file};
    use std::io::ErrorKind;
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("lessons.sqlite3-wal");
    drop(private_file(&path, FileAccess::CreateNew).unwrap());
    for (failure, expected, attempts) in [
        (ErrorKind::PermissionDenied, ErrorKind::PermissionDenied, 1),
        (ErrorKind::NotFound, ErrorKind::WouldBlock, 3),
    ] {
        let mut opens = 0;
        let result = check_readonly_sidecar(&path, |_| {
            opens += 1;
            Err(std::io::Error::from(failure))
        });
        assert!(matches!(result, Err(ActiveMemoryError::Io(error)) if error.kind() == expected));
        assert_eq!(opens, attempts);
    }
}

#[test]
fn interleaved_wal_writer_cannot_mix_identity_and_lesson_snapshots() {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("memory").join("lessons.sqlite3");
    let mut writer = ActiveMemoryStore::open(&path).unwrap();
    let make = |id: &str| LessonMutation::Upsert {
        expected_revision: None,
        draft: Box::new(LessonDraft {
            id: id.into(),
            scope: LessonScope::Repository {
                repository: "repo:one".into(),
                files: vec!["src.rs".into()],
                folders: vec![],
                identifiers: vec![],
                keyword_groups: vec![],
            },
            title: "Stable snapshot".into(),
            recommendation: "Read in one transaction".into(),
            evidence: LessonEvidence {
                run_id: "run".into(),
                node_id: "worker".into(),
                references: vec!["event:1".into()],
                costly_recurring_reason: "Repeated failures cost time".into(),
            },
        }),
    };
    writer.apply_batch(&[make("a")]).unwrap();
    let mut reader = open_readonly(&path).unwrap().unwrap();
    let transaction = reader.transaction().unwrap();
    let version: u32 = transaction
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    writer.apply_batch(&[make("b")]).unwrap();
    let snapshot = read_snapshot(&transaction, &Default::default(), version).unwrap();
    assert_eq!(
        snapshot
            .lessons
            .iter()
            .map(|l| l.id.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
    transaction.commit().unwrap();
    assert_eq!(
        export_memory(&path, &Default::default())
            .unwrap()
            .lessons
            .len(),
        2
    );
}

#[test]
fn revisions_distinguish_multiple_edits_at_one_clock_tick() {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("private").join("lessons.sqlite3");
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    let mut mutation = LessonMutation::Upsert {
        expected_revision: None,
        draft: Box::new(LessonDraft {
            id: "rapid".into(),
            scope: LessonScope::Graph {
                graph_hash: "a".repeat(64),
                node_id: "worker".into(),
                repository: None,
            },
            title: "Rapid edits".into(),
            recommendation: "Compare revisions".into(),
            evidence: LessonEvidence {
                run_id: "run".into(),
                node_id: "worker".into(),
                references: vec!["event:1".into()],
                costly_recurring_reason: "Repeated edits cost time".into(),
            },
        }),
    };
    for expected in [None, Some(1), Some(2)] {
        let LessonMutation::Upsert {
            expected_revision, ..
        } = &mut mutation
        else {
            unreachable!()
        };
        *expected_revision = expected;
        let transaction = store.connection.transaction().unwrap();
        apply_mutation(&transaction, &mutation, 1234).unwrap();
        transaction.commit().unwrap();
        let lesson = export_memory(&path, &Default::default())
            .unwrap()
            .lessons
            .remove(0);
        assert_eq!(lesson.revision, expected.unwrap_or(0) + 1);
        assert_eq!(lesson.created_at, Some(1234));
        assert_eq!(lesson.updated_at, Some(1234));
    }
}
