//! Discover committed submodule links and literal owner/repo references.
mod detectors;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    path::Path,
    thread,
};

pub use super::git_tools::{normalize_slug, origin_slug};
use super::settlement::canonical_ref;
pub use detectors::{SlugReferenceDetector, SubmoduleDetector};

pub const SAMPLE_FILES: usize = 6;
pub type Signals = BTreeMap<String, Vec<String>>;
pub struct RepoDescriptor {
    pub name: String,
    pub repo_id: String,
    pub root: String,
    pub reference: String,
    pub head: String,
    pub slug: String,
}

pub trait RelationDetector: Sync {
    fn kind(&self) -> &'static str;
    fn scan(&self, repo: &RepoDescriptor, others: &[String]) -> Signals;
}

pub const RELATION_DETECTORS: &[&dyn RelationDetector] =
    &[&SubmoduleDetector, &SlugReferenceDetector];

pub fn road_grade(kind: &str, weight: usize) -> usize {
    if kind == "submodule" {
        return 3;
    }
    match weight {
        15.. => 2,
        4.. => 1,
        _ => 0,
    }
}

fn parallel<T: Sync, R: Send>(items: &[T], map: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let chunk_size = items.len().div_ceil(4).max(1);
    thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .map(|chunk| scope.spawn(|| chunk.iter().map(&map).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

fn populated(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::String(s) => !s.is_empty(),
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.),
    }
}

fn repos(entries: &[Value]) -> Vec<RepoDescriptor> {
    let mut seen = BTreeSet::new();
    let candidates: Vec<_> = entries
        .iter()
        .filter(|e| !populated(&e["error"]))
        .filter_map(|entry| {
            let root = entry["repoRoot"].as_str()?;
            let name = entry["factory"].as_str()?;
            (!root.is_empty() && !name.is_empty() && seen.insert(root)).then_some((name, root))
        })
        .collect();
    parallel(&candidates, |&(name, root)| {
        let (reference, head) = canonical_ref(root)?;
        let info = super::git_tools::git_info(Path::new(root))?;
        Some(RepoDescriptor {
            name: name.to_owned(),
            repo_id: info.repo_id,
            root: root.to_owned(),
            reference,
            head,
            slug: info.slug?,
        })
    })
    .into_iter()
    .flatten()
    .collect()
}

struct Scanned<'a> {
    repo: &'a RepoDescriptor,
    signals: BTreeMap<&'static str, Signals>,
}

impl Scanned<'_> {
    fn evidence(&self, other: &Self) -> Evidence<'_> {
        let get = |kind| {
            self.signals
                .get(kind)?
                .get(&other.repo.slug)
                .map(Vec::as_slice)
        };
        Evidence {
            repo: self.repo,
            modules: get("submodule"),
            files: get("reference").unwrap_or_default(),
        }
    }
}

struct Evidence<'a> {
    repo: &'a RepoDescriptor,
    modules: Option<&'a [String]>,
    files: &'a [String],
}

impl Evidence<'_> {
    fn rank(&self) -> (bool, usize, Reverse<&str>) {
        (
            self.modules.is_some(),
            self.files.len(),
            Reverse(&self.repo.name),
        )
    }

    fn summary(&self) -> Value {
        json!({"count": self.files.len(), "files": &self.files[..self.files.len().min(SAMPLE_FILES)]})
    }
}

fn relation(a: &Scanned, b: &Scanned) -> Option<Value> {
    if a.repo.slug == b.repo.slug {
        return None;
    }
    let mut forward = a.evidence(b);
    let mut reverse = b.evidence(a);
    if reverse.rank() > forward.rank() {
        std::mem::swap(&mut forward, &mut reverse);
    }
    let sub = forward.modules.is_some();
    let weight = forward.files.len() + reverse.files.len();
    if !sub && weight == 0 {
        return None;
    }
    let kind = if sub { "submodule" } else { "reference" };
    let paths: BTreeSet<_> = forward
        .modules
        .into_iter()
        .chain(reverse.modules)
        .flatten()
        .collect();
    let mutual =
        !forward.files.is_empty() && !reverse.files.is_empty() || sub && reverse.modules.is_some();
    Some(json!({
        "from": forward.repo.name,
        "to": reverse.repo.name,
        "fromRepoId": forward.repo.repo_id,
        "toRepoId": reverse.repo.repo_id,
        "fromSlug": forward.repo.slug,
        "toSlug": reverse.repo.slug,
        "kind": kind,
        "grade": road_grade(kind,weight),
        "submodule": sub,
        "submodulePaths": paths,
        "weight": weight,
        "mutual": mutual,
        "forward": forward.summary(),
        "reverse": reverse.summary(),
    }))
}

pub fn discover(entries: &[Value], detectors: &[&dyn RelationDetector]) -> Vec<Value> {
    let repos = repos(entries);
    let slugs: BTreeSet<_> = repos.iter().map(|r| r.slug.clone()).collect();
    if slugs.len() < 2 {
        return Vec::new();
    }
    let signals = parallel(&repos, |r| {
        let others: Vec<_> = slugs.iter().filter(|s| **s != r.slug).cloned().collect();
        detectors
            .iter()
            .map(|d| {
                let mut signals = d.scan(r, &others);
                // Hostless owner/repo evidence cannot choose between native
                // repositories on different servers (or independent clones).
                signals.retain(|slug, _| repos.iter().filter(|r| r.slug == *slug).count() == 1);
                (d.kind(), signals)
            })
            .collect()
    });
    let scanned: Vec<_> = repos
        .iter()
        .zip(signals)
        .map(|(repo, signals)| Scanned { repo, signals })
        .collect();
    let mut pairs: Vec<_> = scanned
        .iter()
        .enumerate()
        .flat_map(|(i, a)| scanned[i + 1..].iter().filter_map(move |b| relation(a, b)))
        .collect();
    pairs.sort_by_cached_key(|r| {
        (
            r["submodule"] == false,
            Reverse(r["weight"].as_u64()),
            r["from"].as_str().unwrap_or_default().to_owned(),
            r["to"].as_str().unwrap_or_default().to_owned(),
        )
    });
    pairs
}

pub fn discover_relations(entries: &[Value]) -> Vec<Value> {
    discover(entries, RELATION_DETECTORS)
}
