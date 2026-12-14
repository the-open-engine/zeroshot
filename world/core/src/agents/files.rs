use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub(super) fn mtime(p: &Path) -> Option<f64> {
    fs::metadata(p)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs_f64())
}

pub(super) fn real(p: &Path) -> PathBuf {
    if crate::host::is_protected_user_path(p) {
        return p.to_owned();
    }
    p.canonicalize().unwrap_or_else(|_| p.to_owned())
}

/// Files changed since `cutoff`, newest first.
fn newest_first<T: AsRef<Path>>(paths: Vec<T>, cutoff: f64) -> Vec<T> {
    let mut timed: Vec<_> = paths
        .into_iter()
        .filter_map(|p| Some((mtime(p.as_ref())?, p)))
        .filter(|(t, _)| *t >= cutoff)
        .collect();
    timed.sort_by(|a, b| b.0.total_cmp(&a.0));
    timed.into_iter().map(|(_, p)| p).collect()
}

pub(super) fn latest<T: AsRef<Path>>(paths: Vec<T>, cutoff: f64, limit: usize) -> Vec<T> {
    let mut kept = newest_first(paths, cutoff);
    kept.truncate(limit);
    kept
}

/// The newest files of each folder, shared out in rounds, so a folder that automation fills with
/// thousands of files does not take every place.
pub(super) fn latest_shared<T: AsRef<Path>, K: std::hash::Hash + Eq>(
    paths: Vec<T>,
    cutoff: f64,
    limit: usize,
    group: impl Fn(&T) -> K,
) -> Vec<T> {
    crate::traces::rounds::in_rounds(newest_first(paths, cutoff), group, limit)
}

pub(super) fn json_line(line: &str) -> Option<Value> {
    serde_json::from_str::<Value>(line)
        .ok()
        .filter(Value::is_object)
}

pub(super) fn each_line(p: &Path, mut visit: impl FnMut(Value)) {
    let Ok(file) = File::open(p) else { return };
    for bytes in BufReader::new(file).split(b'\n').map_while(Result::ok) {
        if let Some(row) = json_line(&String::from_utf8_lossy(&bytes)) {
            visit(row)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_full_of_files_does_not_take_every_place() {
        let tmp = tempfile::tempdir().unwrap();
        let file = |folder: &str, name: &str| {
            let dir = tmp.path().join(folder);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(name), "").unwrap();
            dir.join(name)
        };
        let quiet = [file("quiet", "a"), file("other", "b")];
        // Fifty in one folder against one each in two others.
        let busy: Vec<_> = (0..50).map(|i| file("busy", &format!("{i}"))).collect();
        let all: Vec<_> = quiet.iter().chain(&busy).cloned().collect();
        let kept = latest_shared(all.clone(), 0.0, 10, |p| p.parent().unwrap().to_owned());
        assert_eq!(kept.len(), 10);
        assert!(quiet.iter().all(|p| kept.contains(p)));
        assert_eq!(kept.iter().filter(|p| busy.contains(p)).count(), 8);
        assert_eq!(
            latest_shared(all, 0.0, 100, |p| p.parent().unwrap().to_owned()).len(),
            52,
            "room for all keeps all"
        );
        assert!(
            latest_shared(busy, f64::MAX, 10, |p| p.parent().unwrap().to_owned()).is_empty(),
            "older than the cutoff"
        );
    }
}
