//! Cache files are shared with the Python launcher. Reuse parsed records until the file changes.
use crate::{cache_io, host::home_dir};
use parking_lot::Mutex;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::SystemTime;

type Rows = Map<String, Value>;
type Stamp = Option<(SystemTime, u64)>;
struct Entry {
    stamp: Stamp,
    rows: Arc<Rows>,
}

static FILES: LazyLock<Mutex<HashMap<PathBuf, Entry>>> = LazyLock::new(Default::default);

pub(crate) fn directory() -> PathBuf {
    home_dir().join(".cache/zeroshot-world")
}

fn stamp(path: &Path) -> Stamp {
    let meta = path.metadata().ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn current<'a>(files: &'a mut HashMap<PathBuf, Entry>, path: &Path) -> &'a mut Entry {
    let version = stamp(path);
    let item = files.entry(path.to_owned()).or_insert_with(|| Entry {
        stamp: None,
        rows: Arc::default(),
    });
    if version != item.stamp {
        item.rows = Arc::new(cache_io::load_json_cache(path));
        item.stamp = version;
    }
    item
}

pub(crate) fn read(path: &Path) -> Arc<Rows> {
    Arc::clone(&current(&mut FILES.lock(), path).rows)
}

pub(crate) fn merge(path: &Path, rows: Rows) {
    if rows.is_empty() {
        return;
    }
    let mut files = FILES.lock();
    let entry = current(&mut files, path);
    Arc::make_mut(&mut entry.rows).extend(rows);
    cache_io::save_json_cache(path, &entry.rows);
    entry.stamp = stamp(path);
}
