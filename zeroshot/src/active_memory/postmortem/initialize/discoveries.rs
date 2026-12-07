use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};

use super::{HistoricalRun, Result, Session, files, history, invalid, tasks};
use crate::active_memory::{ActiveMemoryStore, Lesson, LessonMutation, MemorySnapshot};
use crate::active_memory::source_guard::SourceGuard;

pub(super) async fn collect(
    session: &Session,
    runs: &[HistoricalRun],
    mut snapshot: MemorySnapshot,
    directory: &Path,
) -> Result<(MemorySnapshot, BTreeSet<String>, Vec<Value>)> {
    let store = session.store()?;
    let mut lessons = snapshot
        .lessons
        .into_iter()
        .map(|lesson| (lesson.id.clone(), lesson))
        .collect::<BTreeMap<_, _>>();
    let mut new_ids = BTreeSet::new();
    let mut rejections = Vec::new();
    for run in runs {
        let (mutations, rejected) = validate_run(session, run, directory).await?;
        rejections.extend(rejected);
        for mutation in mutations {
            if let Some(lesson) = stage(&store, &lessons, mutation)? {
                new_ids.insert(lesson.id.clone());
                lessons.insert(lesson.id.clone(), lesson);
            }
        }
    }
    snapshot.lessons = lessons.into_values().collect();
    files::bounded(&snapshot)?;
    Ok((snapshot, new_ids, rejections))
}

async fn validate_run(
    session: &Session,
    run: &HistoricalRun,
    directory: &Path,
) -> Result<(Vec<LessonMutation>, Vec<Value>)> {
    let loaded = history::discovery(session, run).await?;
    let inspected = run.source_guard(&[]).await;
    let unknown = SourceGuard::default();
    let mut mutations = Vec::new();
    let mut rejections = Vec::new();
    for task in &run.tasks {
        let (input, output) = tasks::response(directory, task)?;
        let source = tasks::response_source(&input, &inspected, &unknown)?;
        let context = loaded.context(session, run).with_source(source);
        let admitted = context
            .mutations(task.role, &input, output)
            .map_err(|reason| {
                invalid(format!("invalid discovery result: {}: {reason}", task.path))
            })?;
        mutations.extend(admitted.mutations);
        rejections.extend(
            admitted
                .rejections
                .into_iter()
                .map(|reason| json!({"run_id":run.run_id,"reason":reason})),
        );
    }
    Ok((mutations, rejections))
}

fn stage(
    store: &ActiveMemoryStore,
    lessons: &BTreeMap<String, Lesson>,
    mutation: LessonMutation,
) -> Result<Option<Lesson>> {
    let LessonMutation::Upsert { draft, .. } = mutation else {
        return Err(invalid("discovery attempted maintenance"));
    };
    // Existing live records win; retained tombstones must never be resurrected.
    if lessons.contains_key(&draft.id) || store.record(&draft.id)?.is_some() {
        return Ok(None);
    }
    Ok(Some(draft.into_lesson(1)))
}
