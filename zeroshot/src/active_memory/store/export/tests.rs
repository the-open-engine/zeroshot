use super::*;
use crate::active_memory::{LessonDraft, LessonEvidence, LessonMutation, LessonScope};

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
