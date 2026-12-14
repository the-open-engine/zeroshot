//! Stream lines with bounded allocation; only reopen changed regular JSONL files.
use super::{Batch, MAX_LINE, Markers};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    time::SystemTime,
};

pub(super) struct CachedFile {
    stamp: (Option<SystemTime>, u64),
    pub batch: Batch,
}

fn finish_line(
    batch: &mut Batch,
    line: &[u8],
    oversized: bool,
    path: &Path,
    factories: &[serde_json::Value],
) {
    if oversized {
        batch.skipped += 1;
        batch.lines += 1;
    } else {
        batch.read_line(line, &path.to_string_lossy(), factories);
    }
}

fn read(path: &Path, factories: &[serde_json::Value]) -> Option<Batch> {
    let file = fs::File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut batch = Batch::default();
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let chunk = reader.fill_buf().ok()?;
        if chunk.is_empty() {
            break;
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let n = end.map_or(chunk.len(), |n| n + 1);
        oversized |= line.len() + n > MAX_LINE + 1;
        if !oversized {
            line.extend_from_slice(&chunk[..n]);
        }
        reader.consume(n);
        if end.is_some() {
            if !oversized {
                line.pop();
            }
            finish_line(&mut batch, &line, oversized, path, factories);
            line.clear();
            oversized = false;
        }
    }
    if oversized || !line.is_empty() {
        finish_line(&mut batch, &line, oversized, path, factories);
    }
    Some(batch)
}

pub(super) fn refresh(store: &mut Markers, directory: &Path, reroute: bool) -> bool {
    let mut changed = reroute;
    let mut seen = std::collections::BTreeSet::new();
    let mut paths: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    paths.sort();
    for path in paths {
        if path.extension().is_none_or(|e| e != "jsonl") {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        seen.insert(path.clone());
        let stamp = (meta.modified().ok(), meta.len());
        if !reroute && store.files.get(&path).is_some_and(|f| f.stamp == stamp) {
            continue;
        }
        let Some(mut batch) = read(&path, &store.factories) else {
            continue;
        };
        store.revision += 1;
        for marker in batch.markers.values_mut() {
            marker.revision = store
                .files
                .get(&path)
                .and_then(|old| old.batch.markers.get(&marker.id))
                .filter(|old| {
                    let mut prior = (*old).clone();
                    // Preserve unchanged occurrences, not newly appended identical definitions.
                    prior.revision = 0;
                    prior == *marker
                })
                .map_or(store.revision, |old| old.revision);
        }

        store.files.insert(path, CachedFile { stamp, batch });
        changed = true;
    }
    store.files.retain(|path, _| {
        let keep = seen.contains(path);
        changed |= !keep;
        keep
    });
    changed
}
