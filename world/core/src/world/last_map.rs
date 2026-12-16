//! The last complete map, kept between launches so a new window opens on it while live data loads.
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::{WorldSnapshot, entries::rows};
use crate::{cache_io, traces};

/// A full map is about 1 MB; saving it every few minutes keeps it current without rewriting it each refresh.
/// A change to which towns there are or the roads between them is saved at once, so a restart never opens
/// on an older layout that then rearranges.
const SAVE_EVERY: Duration = Duration::from_secs(300);
const FORGET_AFTER: Duration = Duration::from_secs(30 * 24 * 3600);
/// Agents and runs that were active when the map was saved may have stopped since, and the startup
/// preview drops replay history anyway. The towns and roads stay.
const EMPTIED: [&str; 4] = [
    "externalAgents",
    "expeditions",
    "expeditionTimeline",
    "externalAgentTimeline",
];

#[derive(Default)]
pub(super) struct LastMap {
    selection: Mutex<Option<Selection>>,
}

struct Selection {
    file: PathBuf,
    saved: Option<(Instant, u64)>,
}

impl LastMap {
    /// A refresh can change the selected repositories without restarting the server.
    pub(super) fn prime(&self, key: &str) {
        let name = format!("last-map-v2-{:016x}.json", fnv1a(key.as_bytes()));
        self.prime_at(traces::cache::directory().join(name));
    }

    fn prime_at(&self, file: PathBuf) {
        let mut selection = self.selection.lock();
        if selection
            .as_ref()
            .is_none_or(|current| current.file != file)
        {
            *selection = Some(Selection { file, saved: None });
        }
    }

    /// Save a complete map once per `SAVE_EVERY`, and at once when its layout changed.
    pub(super) fn save(&self, data: &Value) {
        let mut selection = self.selection.lock();
        let Some(Selection { file, saved }) = selection.as_mut() else {
            return;
        };
        let shape = layout_shape(data);
        if saved.is_some_and(|(at, was)| was == shape && at.elapsed() < SAVE_EVERY) {
            return;
        }
        let Some(map) = startup_copy(data) else {
            return;
        };
        cache_io::save_json_cache(file, &map);
        *saved = Some((Instant::now(), shape));
        prune(file);
    }

    /// Nothing until the refresh worker has primed the file: handlers never run discovery themselves.
    pub(super) fn load(&self) -> Option<String> {
        let file = self.selection.lock().as_ref()?.file.clone();
        let text = std::fs::read_to_string(file).ok()?;
        if text.is_empty() {
            return None;
        }
        let parsed: Value = serde_json::from_str(&text).ok()?;
        if parsed["schema"].as_u64().unwrap_or(0) < 2 {
            return None;
        }
        // Validate the saved snapshot before embedding it.
        serde_json::to_string(&startup_copy(&parsed)?).ok()
    }
}

/// A map with every repo and its history read.
pub(super) fn is_complete(data: &Value) -> bool {
    data["loading"] != true && data["hydrating"] != true && !rows(&data["factories"]).is_empty()
}

/// What decides where towns and highways go: the repositories on the map, and the roads between them by grade.
/// Reference counts within a grade, folders and activity leave it unchanged.
fn layout_shape(data: &Value) -> u64 {
    let field = |item: &Value, key: &str| item[key].to_string();
    let mut parts: Vec<String> = rows(&data["factories"])
        .iter()
        .map(|f| {
            format!(
                "town {} {} {}",
                field(f, "factory"),
                field(f, "repoId"),
                field(f, "kind")
            )
        })
        .collect();
    parts.extend(rows(&data["relations"]).iter().map(|r| {
        let ends = format!(
            "{} {} {} {}",
            field(r, "from"),
            field(r, "fromRepoId"),
            field(r, "to"),
            field(r, "toRepoId")
        );
        format!(
            "road {ends} {} {} {}",
            field(r, "grade"),
            field(r, "mutual"),
            field(r, "submodule")
        )
    }));
    parts.sort();
    fnv1a(parts.join("\n").as_bytes())
}

/// The map as the next launch should first show it: marked as cached, without live activity or replay history.
fn startup_copy(data: &Value) -> Option<serde_json::Map<String, Value>> {
    if !is_complete(data) {
        return None;
    }
    let mut map = data.as_object()?.clone();
    for key in EMPTIED {
        map.insert(key.into(), json!([]));
    }
    // Health from an earlier launch verifies nothing about runs now.
    map.remove("runDiscovery");
    map.insert("cached".into(), json!(true));
    map.insert("schema".into(), json!(2));
    // Keep the collector's raw data intact; this copy is the public startup publication.
    WorldSnapshot::from_value(Value::Object(map))
        .ok()?
        .to_value()
        .as_object()
        .cloned()
}

/// Each selection of targets keeps its own map; drop those not opened for a month.
fn prune(current: &Path) {
    let Some(entries) = current.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > FORGET_AFTER));
        if stale && path != current && name.starts_with("last-map-") && name.ends_with(".json") {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A hash that stays the same across builds and toolchains, unlike `DefaultHasher`.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_targets_keeps_each_preview_with_its_selection() {
        let dir = tempfile::tempdir().unwrap();
        let map = LastMap::default();
        let a = dir.path().join("last-map-a.json");
        let b = dir.path().join("last-map-b.json");
        map.prime_at(a.clone());
        map.save(&json!({"schemaVersion": 1, "at": "first", "factories": [{"factory":"alpha"}]}));
        map.prime_at(b);
        assert!(map.load().is_none());
        // A new selection can have the same layout and still needs its own save.
        map.save(&json!({"schemaVersion": 1, "at": "second", "factories": [{"factory":"alpha"}]}));
        let saved = || serde_json::from_str::<Value>(&map.load().unwrap()).unwrap();
        assert_eq!(saved()["at"], "second");
        map.save(&json!({"schemaVersion": 1, "at": "third", "factories": [{"factory":"beta"}]}));
        map.prime_at(a);
        assert_eq!(saved()["at"], "first");
    }

    #[test]
    fn a_new_town_or_road_is_saved_at_once_and_other_changes_wait() {
        let dir = tempfile::tempdir().unwrap();
        let map = LastMap::default();
        map.prime_at(dir.path().join("last-map.json"));
        let saved_at =
            || serde_json::from_str::<Value>(&map.load().unwrap()).unwrap()["at"].clone();
        let road = |weight: u64, grade: u64| json!([{"from": "a", "to": "b", "weight": weight, "grade": grade}]);
        let towns = json!([{"factory": "a"}, {"factory": "b"}]);
        map.save(
            &json!({"schemaVersion": 1, "at": "1", "factories": towns, "relations": road(4, 1)}),
        );
        map.save(
            &json!({"schemaVersion": 1, "at": "2", "factories": towns, "relations": road(9, 1)}),
        );
        assert_eq!(
            saved_at(),
            "1",
            "more references on the same road wait for the next save"
        );
        map.save(
            &json!({"schemaVersion": 1, "at": "3", "factories": towns, "relations": road(15, 2)}),
        );
        assert_eq!(
            saved_at(),
            "3",
            "a road paved to a higher grade is saved at once"
        );
        let more = json!([{"factory": "a"}, {"factory": "b"}, {"factory": "c"}]);
        map.save(
            &json!({"schemaVersion": 1, "at": "4", "factories": more, "relations": road(15, 2)}),
        );
        assert_eq!(saved_at(), "4", "a new town is saved at once");
    }

    #[test]
    fn a_saved_map_loads_back_once_and_old_selections_are_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("last-map-0000000000000001.json");
        let other = dir.path().join("notes.json");
        std::fs::write(&old, "{}").unwrap();
        std::fs::write(&other, "{}").unwrap();
        let month_ago = std::time::SystemTime::now() - FORGET_AFTER - Duration::from_secs(60);
        for path in [&old, &other] {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(month_ago)
                .unwrap();
        }
        let map = LastMap::default();
        assert!(
            map.load().is_none(),
            "nothing before the worker primes the file"
        );
        map.prime_at(dir.path().join("last-map-00000000000000ff.json"));
        assert!(map.load().is_none());
        for incomplete in [
            json!({"schemaVersion": 1, "at": "t", "loading": true, "factories": [{"factory": "a"}]}),
            json!({"schemaVersion": 1, "at": "t", "hydrating": true, "factories": [{"factory": "a"}]}),
            json!({"schemaVersion": 1, "at": "t", "factories": []}),
        ] {
            map.save(&incomplete);
            assert!(map.load().is_none(), "an incomplete map is never saved");
        }
        map.save(&json!({
            "schemaVersion": 1,
            "at": "t", "factories": [{"factory": "a"}], "relations": [{"from": "a", "to": "b"}],
            "externalAgents": [{"id": "claude:1", "state": "working"}], "expeditions": [{"id": "run"}],
            "externalAgentTimeline": [1], "expeditionTimeline": [2]
        }));
        let saved: Value = serde_json::from_str(&map.load().unwrap()).unwrap();
        assert_eq!(
            (&saved["at"], &saved["cached"]),
            (&json!("t"), &json!(true))
        );
        for key in EMPTIED {
            assert_eq!(saved[key], json!([]), "{key}");
        }
        assert_eq!(saved["relations"], json!([{"from": "a", "to": "b"}]));
        map.save(&json!({"schemaVersion": 1, "at": "later", "factories": [{"factory": "a"}], "relations": [{"from": "a", "to": "b"}]}));
        let kept: Value = serde_json::from_str(&map.load().unwrap()).unwrap();
        assert_eq!(kept["at"], "t", "saves of the same layout are spaced out");
        assert!(
            !old.exists(),
            "a month-old map of another selection is pruned"
        );
        assert!(other.exists(), "other cache files are left alone");
    }
}
