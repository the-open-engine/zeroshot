use super::Repo;
use zeroshot_world_core::host::{Host, default_host, run_strings};

/// Commit one new source file at a fixed date, so commits tie on date, and return its SHA.
fn commit(r: &Repo, name: &str) -> String {
    r.stage(&format!("src/{name}.rs"), "fn main() {}\n");
    r.commit("2026-01-01T00:00:00Z", name);
    let out = default_host().run(
        &run_strings(&["git", "rev-parse", "HEAD"]),
        Some(r.0.path()),
        5,
        None,
    );
    assert!(out.ok());
    out.out.trim().to_owned()
}

#[test]
fn release_replay_is_the_exact_git_range_despite_equal_dates_and_later_work() {
    let r = Repo::new();
    let previous = commit(&r, "before");
    r.git(&["tag", "v1"]);
    let first = commit(&r, "one");
    let second = commit(&r, "two");
    r.git(&["tag", "-a", "v2", "-m", "second release"]);
    commit(&r, "later");
    r.git(&["checkout", "-qb", "feature"]);
    commit(&r, "unreleased");
    r.git(&["tag", "v3"]);
    let data = r.data();
    let replay = &data["releaseReplay"];
    assert_eq!(replay["previousTag"], "v1");
    assert_eq!(replay["latestTag"], "v2");
    assert_eq!(replay["previousCommit"], previous);
    assert_eq!(replay["latestCommit"], second);
    let commits = replay["commits"].as_array().unwrap();
    assert_eq!(
        commits
            .iter()
            .map(|c| c["sha"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [first, second]
    );
    assert_eq!(replay["settlement"]["totalCommits"], 2);
    let frames = replay["settlement"]["timeline"].as_array().unwrap();
    assert_eq!(
        frames
            .iter()
            .map(|f| f["total"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(frames[0]["totalLoc"], 1);
    assert_eq!(frames[2]["totalLoc"], 3);
    assert!(
        frames
            .windows(2)
            .all(|w| w[0]["at"].as_str() < w[1]["at"].as_str())
    );
    assert_eq!(replay["folders"][0]["commits"], 2);
    assert_eq!(replay["folders"][0]["files"], 3);
}

#[test]
fn release_replay_fallback_and_tag_only_cache_invalidation() {
    let r = Repo::new();
    commit(&r, "base");
    assert!(r.data()["releaseReplay"].is_null());
    r.git(&["tag", "v1"]);
    commit(&r, "change");
    assert!(r.data()["releaseReplay"].is_null());
    r.git(&["tag", "-a", "alias-v1", "v1", "-m", "same boundary"]);
    assert!(
        r.data()["releaseReplay"].is_null(),
        "two tag names at one commit are one boundary"
    );
    r.git(&["tag", "v2"]);
    assert_eq!(
        r.data()["releaseReplay"]["latestTag"],
        "v2",
        "adding a tag without moving HEAD refreshes the replay"
    );
    r.git(&["tag", "-d", "v2"]);
    assert!(r.data()["releaseReplay"].is_null());
}

#[test]
fn release_boundaries_follow_default_branch_order_instead_of_tag_name_or_tag_date() {
    let r = Repo::new();
    commit(&r, "base");
    r.git(&["tag", "z-old"]);
    r.git(&["checkout", "-qb", "topic"]);
    commit(&r, "topic");
    r.git(&["tag", "v999"]);
    r.git(&["checkout", "main"]);
    commit(&r, "main");
    r.git(&["merge", "--no-ff", "topic", "-m", "merge topic"]);
    r.git(&["tag", "a-latest"]);
    let replay = &r.data()["releaseReplay"];
    assert_eq!(replay["previousTag"], "z-old");
    assert_eq!(replay["latestTag"], "a-latest");
    assert_eq!(
        replay["commits"].as_array().unwrap().len(),
        3,
        "the range includes merged commits, but side-branch tags do not set release boundaries"
    );
}

#[test]
fn moving_default_branch_invalidates_release_while_checkout_head_and_tags_stay_the_same() {
    let r = Repo::new();
    commit(&r, "base");
    r.git(&["tag", "v1"]);
    commit(&r, "main");
    r.git(&["tag", "v2"]);
    r.git(&["checkout", "-qb", "feature"]);
    commit(&r, "feature");
    r.git(&["tag", "v3"]);
    assert_eq!(r.data()["releaseReplay"]["latestTag"], "v2");
    r.git(&["branch", "-f", "main", "feature"]);
    assert_eq!(r.data()["releaseReplay"]["latestTag"], "v3");
}
