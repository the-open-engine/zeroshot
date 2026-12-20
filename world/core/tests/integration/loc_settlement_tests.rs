use crate::git_fixture as fixture;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::atomic::{AtomicI64, AtomicUsize, Ordering},
};
use tempfile::{TempDir, tempdir};
use time::OffsetDateTime;
use zeroshot_world_core::{
    host::{CmdResult, Host},
    repo::{self, git_tools, loc},
};

mod checkout_identity;

struct Repo(TempDir);
impl Repo {
    fn new() -> Self {
        let repo = Self(tempdir().unwrap());
        repo.git(&["init", "-qb", "main"]);
        repo
    }
    fn root(&self) -> &str {
        self.0.path().to_str().unwrap()
    }
    fn git(&self, args: &[&str]) {
        fixture::git(self.0.path(), args);
    }
    fn stage(&self, path: &str, content: impl AsRef<[u8]>) {
        fixture::stage(self.0.path(), path, content);
    }
    fn commit(&self, date: &str, subject: &str) {
        self.git(&["commit", "-qm", subject, "--date", date]);
    }
    fn data(&self) -> Value {
        repo::repo_settlement(self.root()).unwrap()
    }
}

fn folder<'a>(data: &'a Value, name: &str) -> &'a Value {
    data["folders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == name)
        .unwrap()
}

const NOV: &str = "2026-11-01T10:00:00Z";
const DEC: &str = "2026-12-07T10:00:00Z";

#[test]
fn growth_dates_folders_recent_commits_and_invalidation() {
    let r = Repo::new();
    assert_eq!(repo::repo_settlement(r.root()).unwrap()["totalCommits"], 0);
    r.stage("core/first/a.py", "x = 1\n");
    r.commit(NOV, "init core");
    r.stage("core/later/b.py", "y = 2\n");
    r.stage("docs/guide.md", "# hi\n");
    r.commit("2026-11-10T10:00:00Z", "add docs");
    r.git(&["rm", "-q", "core/first/a.py"]);
    r.stage("ui/app.js", "hello\n");
    r.commit(DEC, "add ui");
    let data = r.data();
    assert_eq!(data["ref"], "HEAD");
    assert_eq!(data["firstAt"], NOV);
    assert_eq!(data["lastAt"], DEC);
    assert_eq!(data["totalCommits"], 3);
    let names: Vec<_> = data["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["core", "docs", "ui"]);
    // A removed child must survive in earlier samples, and a future one must not leak back.
    let samples = folder(&data, "core")["childHistory"].as_array().unwrap();
    let paths: Vec<BTreeSet<_>> = samples
        .iter()
        .map(|sample| {
            sample["children"]
                .as_array()
                .unwrap()
                .iter()
                .map(|child| child["path"].as_str().unwrap())
                .collect()
        })
        .collect();
    assert_eq!(
        paths,
        [
            BTreeSet::from(["core/first"]),
            BTreeSet::from(["core/first", "core/later"]),
            BTreeSet::from(["core/later"])
        ]
    );
    assert_eq!(folder(&data, "docs")["commits7d"], 0);
    assert_eq!(
        folder(&data, "core")["recentCommits"][0]["subject"],
        "add ui"
    );
    assert_eq!(
        data["timeline"][0],
        json!({"at":NOV,"total":1,"totalLoc":1,"folders":{"core":1},"folderLoc":{"core":1},"folderFiles":{"core":1}})
    );
    assert_eq!(
        data["timeline"][2]["folders"],
        json!({"core":3,"docs":1,"ui":1})
    );
    r.stage("ui/view.js", "export default 1;\n");
    r.commit(DEC, "expand ui");
    let updated = r.data();
    assert_ne!(updated["head"], data["head"]);
    assert_eq!(updated["totalCommits"], 4);
    assert_eq!(folder(&updated, "ui")["files"], 2);
    assert_eq!(folder(&updated, "ui")["commits"], 2);
}

#[test]
fn shrinkage_skips_generated_minified_binary_and_vendored_files() {
    let r = Repo::new();
    r.stage("core/app.py", "x\n".repeat(100));
    r.stage(
        "core/auto.py",
        format!("# @generated\n{}", "g\n".repeat(80)),
    );
    r.stage("core/bundle.css", "x".repeat(2600));
    for path in [
        "dist/out.css",
        "vendor/app.min.css",
        "data/stats.json",
        "data/airports.csv",
    ] {
        r.stage(path, "x\n".repeat(100));
    }
    r.commit(NOV, "code and noise");
    r.stage("assets/image.py", b"\x00\n");
    r.commit("2026-11-05T10:00:00Z", "add binary");
    r.stage("core/app.py", "x\n".repeat(40));
    r.stage("docs/readme.md", "a\nb\nc\n");
    r.commit(DEC, "shrink");
    let data = r.data();
    assert_eq!(data["totalLoc"], 40);
    assert_eq!(folder(&data, "core")["loc"], 40);
    for name in ["docs", "data", "dist", "vendor", "assets"] {
        assert_eq!(folder(&data, name)["loc"], 0);
    }
    let timeline = data["timeline"].as_array().unwrap();
    assert_eq!(
        timeline
            .iter()
            .map(|f| f["totalLoc"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [100, 100, 40]
    );
    assert_eq!(timeline[0]["folderLoc"]["core"], 100);
    assert_eq!(timeline[2]["folderLoc"], json!({"core":40}));
}

#[test]
fn linguist_attributes_are_read_from_the_measured_tree() {
    let r = Repo::new();
    let attr = "big.py linguist-generated=true\nvendor.py linguist-vendored=true\nmanual.py linguist-documentation=true\n";
    r.stage("custom/.gitattributes", attr);
    for path in ["custom/big.py", "custom/vendor.py", "custom/manual.py"] {
        r.stage(path, "x\n".repeat(40));
    }
    r.stage("src/real.py", "a\nb\nc");
    r.commit(DEC, "attrs");
    fixture::write(r.0.path(), "custom/.gitattributes", "");
    let data = r.data();
    assert_eq!(data["totalLoc"], 43);
    assert_eq!(folder(&data, "custom")["loc"], 40);
    assert_eq!(folder(&data, "custom")["stack"], "docs");
    assert_eq!(folder(&data, "src")["loc"], 3);
    let paths = ["src/real.py", "custom/big.py", "custom/.gitattributes"].map(str::to_owned);
    assert_eq!(loc::scan_repo(r.0.path(), &paths).total_loc, 43);
    assert_eq!(loc::scan_ref(r.root(), "HEAD").total_loc, 43);
}

/// Stack thresholds live in the line scanner, which settlement reports as-is.
fn stacks(files: &[(&str, usize)]) -> loc::Scan {
    let dir = tempdir().unwrap();
    let paths = files
        .iter()
        .map(|&(path, lines)| {
            fixture::write(dir.path(), path, "line\n".repeat(lines));
            path.to_owned()
        })
        .collect::<Vec<_>>();
    loc::scan_repo(dir.path(), &paths)
}

#[test]
fn stacks_and_docs_primary_thresholds() {
    let poly = stacks(&[
        ("crates/lib.rs", 60),
        ("frontend/app.tsx", 40),
        ("docs/guide.md", 10),
        ("infra/Dockerfile", 2),
        ("data/events.jsonl", 1),
    ]);
    assert_eq!(poly.stack.as_deref(), Some("systems"));
    assert_eq!(poly.stacks, ["systems", "web"]);
    for (name, stack) in [
        ("crates", "systems"),
        ("frontend", "web"),
        ("docs", "docs"),
        ("infra", "infra"),
        ("data", "data"),
    ] {
        assert_eq!(poly.dir_stacks[name], stack);
    }
    let kb = stacks(&[
        ("kb/a.md", 18),
        ("kb/b.md", 18),
        ("kb/c.md", 18),
        ("kb/d.md", 18),
        ("kb/e.md", 18),
        ("tools/a.py", 45),
        ("scripts/a.js", 60),
    ]);
    assert_eq!(kb.total_loc, 195);
    assert_eq!(kb.stack.as_deref(), Some("docs"));
    let docs = stacks(&[
        ("docs/guide.md", 44),
        ("tools/a.mjs", 30),
        ("tools/b.py", 26),
    ]);
    assert_eq!(docs.total_loc, 100);
    assert_eq!(docs.stack.as_deref(), Some("docs"));
    let stubs = stacks(&[("src/app.py", 120), ("docs/a.md", 1), ("docs/b.md", 1)]);
    assert_eq!(stubs.total_loc, 120);
    assert!(
        !stubs.loc_by_dir.contains_key("docs"),
        "docs stubs add no lines"
    );
}

#[test]
fn roots_branches_and_folder_matching() {
    let r = Repo::new();
    r.stage("models/fit.py", "x\n");
    r.commit(DEC, "base");
    let path = r.0.path().join("models");
    let root = repo::repo_root(&path).unwrap();
    assert_eq!(Path::new(&root), r.0.path().canonicalize().unwrap());
    assert!(repo::repo_root(&path.join("absent")).is_none());
    assert!(repo::repo_root(&r.0.path().join(".git")).is_none());
    r.git(&[
        "remote",
        "add",
        "origin",
        "git@github.com:the-open-engine/sample.git",
    ]);
    assert_eq!(
        git_tools::origin_slug(&root).as_deref(),
        Some("the-open-engine/sample")
    );
    let names = ["models", "tests"].map(str::to_owned);
    for (cmd, want) in [
        ("/repo/models/fit.py", Some("models")),
        ("pytest tests/a.py", Some("tests")),
        ("pytest mytests/a", None),
    ] {
        assert_eq!(
            repo::match_folder(Some(cmd), Some("/repo"), &names).as_deref(),
            want
        );
    }
    assert_eq!(repo::default_branch(r.root()), "main");
    r.git(&["branch", "-m", "master"]);
    assert_eq!(repo::default_branch(r.root()), "master");
    r.git(&["branch", "-m", "stable"]);
    assert_eq!(repo::default_branch(r.root()), "HEAD");
    r.git(&["checkout", "--detach"]);
    assert_eq!(repo::current_branch(r.root()).as_deref(), Some("HEAD"));
}

#[test]
fn lane_diff_uses_merge_base_and_includes_dirty_and_untracked_paths() {
    let r = Repo::new();
    r.stage("core/a.py", "a\nb\n");
    r.stage("docs/x.md", "old\n");
    r.commit(NOV, "base");
    assert!(repo::lane_diff(r.root(), "main", &[]).is_none());
    r.git(&["checkout", "-qb", "feature/work"]);
    r.stage("core/a.py", "a\nb\nc\nd\n");
    r.commit(DEC, "feature");
    r.git(&["checkout", "main"]);
    r.stage("unrelated/u.txt", "noise\n");
    r.commit(DEC, "main advanced");
    r.git(&["checkout", "feature/work"]);
    fixture::write(r.0.path(), "docs/x.md", "");
    fixture::write(r.0.path(), "docs/new.md", "draft\n");
    fixture::write(r.0.path(), ".hidden", "draft\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("core/a.py", r.0.path().join("link")).unwrap();
    let diff = repo::lane_diff(r.root(), "main", &[]).unwrap();
    assert_eq!(
        diff,
        json!({"branch":"feature/work","files":3,"added":2,"deleted":1,"folders":["core","docs"],
        "folderStats":[{"name":"core","files":1,"added":2,"deleted":0},{"name":"docs","files":2,"added":0,"deleted":1}],
        "topFiles":[{"path":"core/a.py","added":2,"deleted":0},{"path":"docs/x.md","added":0,"deleted":1},{"path":"docs/new.md","added":0,"deleted":0}]})
    );
}

struct Fake {
    respond: fn(&[String]) -> Value,
    calls: AtomicUsize,
    seconds: AtomicI64,
}
impl Fake {
    fn new(respond: fn(&[String]) -> Value) -> Self {
        Self {
            respond,
            calls: 0.into(),
            seconds: 100.into(),
        }
    }
}
impl Host for Fake {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(self.seconds.load(Ordering::Relaxed)).unwrap()
    }
    fn run(&self, cmd: &[String], _: Option<&Path>, _: u64, _: Option<&str>) -> CmdResult {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let value = (self.respond)(cmd);
        CmdResult {
            code: i32::from(value.is_null()),
            out: value.to_string(),
            err: String::new(),
        }
    }
}

#[test]
fn checkpoint_summary_tracks_visited_order_max_loop_and_latest_iterations() {
    let host = Fake::new(|cmd| {
        assert_eq!(cmd, ["zeroshot", "checkpoints", "run-loop"]);
        json!({"items":[{"node":"worker","loopIterations":[4]},{"node":"review","loopIterations":[1,3]},{"node":"worker","loopIterations":[2,"skip"]}]})
    });
    let value = repo::run_checkpoints("run-loop", &host);
    assert_eq!(
        value,
        [json!({"count":3,"loopIteration":4,"loopIterations":[2],"visited":["worker","review"]})]
    );
    assert_eq!(repo::run_checkpoints("run-loop", &host), value);
    assert_eq!(host.calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        repo::run_checkpoints("run-bad", &Fake::new(|_| Value::Null)),
        [json!({"count":0,"loopIteration":0,"loopIterations":[],"visited":[]})]
    );
}

#[test]
fn each_sample_uses_its_own_folders_and_attributes_even_across_releases() {
    let r = Repo::new();
    r.stage("retired/lib/a.rs", "x\n".repeat(120));
    r.stage("media/empty.txt", "");
    r.stage("engine/gen.rs", "x\n".repeat(30));
    r.stage(".gitattributes", "engine/gen.rs linguist-generated\n");
    r.commit(NOV, "first");
    r.git(&["tag", "v1"]);
    r.git(&["rm", "-qr", "media", "retired", ".gitattributes"]);
    r.commit(
        "2026-11-02T10:00:00Z",
        "delete old folders and reclassify the engine",
    );
    r.stage("media/bytes.bin", [0, 255]);
    r.stage("media/second.txt", "");
    r.commit(DEC, "bring media back");
    r.git(&["tag", "v2"]);
    let data = r.data();
    assert_eq!(data["folders"].as_array().unwrap().len(), 2);
    for state in [&data, &data["releaseReplay"]["settlement"]] {
        let legacy = &state["historicalFolders"][0];
        assert_eq!(legacy["name"], "retired");
        assert_eq!(legacy["childHistory"][0]["children"][0]["loc"], 120);
        let frames = &state["timeline"];
        assert_eq!(frames[0]["totalLoc"], 120);
        assert_eq!(
            frames[0]["folderFiles"],
            json!({"retired":1,"media":1,"engine":1})
        );
        assert_eq!(frames[1]["totalLoc"], 30);
        assert_eq!(frames[1]["folderFiles"], json!({"engine":1}));
        assert_eq!(frames[2]["folderFiles"], json!({"engine":1,"media":2}));
    }
}

#[test]
fn sampled_trees_do_not_mix_parallel_branches_or_let_future_folders_take_old_plots() {
    let r = Repo::new();
    r.stage("original/one.rs", "one\n");
    r.commit(NOV, "root");
    r.git(&["checkout", "-qb", "side"]);
    r.stage("branch/two.rs", "two\n");
    r.commit("2026-11-02T10:00:00Z", "side");
    r.git(&["checkout", "-q", "main"]);
    r.stage("trunk/three.rs", "three\n");
    r.commit("2026-11-03T10:00:00Z", "trunk");
    r.git(&["merge", "--no-ff", "-qm", "merge", "side"]);
    for i in 0..12 {
        r.stage(&format!("new{i}/lib.rs"), "a\nb\n");
    }
    r.commit(DEC, "new districts");
    let data = r.data();
    let frames = data["timeline"].as_array().unwrap();
    assert_eq!(frames[0]["folderFiles"], json!({"original":1}));
    assert_eq!(frames[1]["totalLoc"], 2);
    assert_eq!(frames[2]["totalLoc"], 2);
    assert_ne!(frames[1]["folderFiles"], frames[2]["folderFiles"]);
    assert_eq!(
        frames[3]["folderFiles"],
        json!({"original":1,"branch":1,"trunk":1})
    );
    assert_eq!(frames[4]["folderFiles"].as_object().unwrap().len(), 12);
    assert!(frames[4]["folderFiles"]["original"].is_null());
}

#[test]
fn large_districts_expand_multi_level_subfolders_and_export_public_village_atlas() {
    let r = Repo::new();
    for i in 0..10 {
        r.stage(
            &format!("platform/packages/mod{i}/index.ts"),
            "export const x = 1;\n".repeat(450 + i * 20),
        );
    }
    r.stage(
        "crates/engine/src/planner/dag.rs",
        "pub fn plan() {}\n".repeat(1_800),
    );
    r.stage(
        "crates/engine/src/runner/exec.rs",
        "pub fn run() {}\n".repeat(1_500),
    );
    r.stage("crates/cli/src/main.rs", "fn main() {}\n".repeat(400));
    r.commit(DEC, "add multi-level modules");
    let data = r.data();
    let children = folder(&data, "platform")["children"].as_array().unwrap();
    assert_eq!(children.len(), 10);
    assert!(children.iter().all(|c| {
        c["path"]
            .as_str()
            .unwrap()
            .starts_with("platform/packages/mod")
    }));
    let crate_paths: BTreeSet<_> = folder(&data, "crates")["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    assert!(
        crate_paths.contains("crates/engine/src/planner")
            && crate_paths.contains("crates/engine/src/runner"),
        "expected recursive multi-level expansion inside crates/engine/src, got {crate_paths:?}"
    );

    let head = data["head"].as_str().unwrap();
    let atlas = zeroshot_world_core::repo::village::public_folder_atlas(r.root(), head).unwrap();
    assert_eq!(atlas["grouping"], "folders");
    assert_eq!(atlas["version"], "public");
    assert!(atlas["root"]["id"].is_u64());
    assert!(!atlas["tiles"].as_object().unwrap().is_empty());
    let serialized = atlas.to_string();
    assert!(
        !serialized.contains(head),
        "public village atlas must not leak commit SHAs"
    );
}
