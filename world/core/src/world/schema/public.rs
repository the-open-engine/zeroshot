//! Public snapshot sanitization for safe website and showcase embeds.
use super::*;

impl SnapshotData {
    /// Strip local machine paths, private agent sessions, operational timelines,
    /// and heavy checkout-only data while preserving settlements, folders, and
    /// cross-repository relation edges.
    pub fn sanitize_public(&mut self) {
        self.workspaces = None;
        self.expeditions.clear();
        self.expedition_timeline.clear();
        self.external_agents.clear();
        self.external_agent_timeline.clear();
        self.harnesses = None;
        self.host = Some(HostConfig {
            local_actions: Some(false),
            village: Some(false),
            ..Default::default()
        });
        self.host_revision = None;
        self.markers = None;
        self.marker_diagnostics = None;
        self.collisions = None;
        self.loading = None;
        self.hydrating = None;
        self.cached = None;
        self.hidden_targets = None;
        self.run_discovery = None;
        self.extra.clear();

        for factory in &mut self.factories {
            factory.sanitize_public();
        }
        for relation in &mut self.relations {
            relation.sanitize_public();
        }
    }

    pub fn into_public(mut self) -> Self {
        self.sanitize_public();
        self
    }

    /// Validate against the wire contract, sanitize for public embedding, and serialize.
    pub fn publish_public(value: Value) -> serde_json::Result<(Self, Vec<u8>)> {
        let typed = Self::from_value(value)?.into_public();
        serde_json::to_vec(&typed).map(|bytes| (typed, bytes))
    }
}

impl Factory {
    pub fn sanitize_public(&mut self) {
        // Local machine paths and working-tree checkout metadata.
        self.repo_root = None;
        self.checkout_root = None;
        if self.error.is_some() {
            self.error = Some("repository unavailable".to_owned());
        }
        self.branch = None;
        self.worktree = None;
        self.upstream_known = None;
        self.pr_status = None;
        self.pull_requests = None;
        self.dirty = None;
        self.unpushed = None;
        self.ahead = None;
        self.diff = None;
        self.branches = None;

        // Keep repositories as full towns rather than meta towers.
        self.targets = Some(Vec::new());
        self.auto = None;
        self.active = Some(false);
        self.last_agent_activity_at = None;

        // Private operational, factory, and agent data.
        self.roster = None;
        self.lanes = None;
        self.graph = None;
        self.graph_profiles = None;
        self.work_source = None;
        self.run_timeline = None;
        self.ledger_timeline = None;
        self.change_timeline = None;
        self.queue_timeline = None;
        self.epic_timeline = None;
        self.alert_timeline = None;
        self.changes = None;
        self.history = None;
        self.categories = None;
        self.history_total = None;
        self.delivered_total = None;
        self.jobs_last24h = None;
        self.delivered_last24h = None;
        self.kept_changes = None;
        self.stall_config = None;
        self.paused = None;
        self.last_run_failed = None;
        self.epics = None;
        self.owner_alerts = None;
        self.triggers = None;
        self.can_start = None;
        self.operations = None;
        self.last_delivery = None;
        self.change_under_evaluation = None;
        self.stalled = None;
        self.waiting = None;
        self.pipeline = None;

        // Strip commit hashes, commit messages, release replay, and extra fields from settlements and folders.
        if let Some(settlement) = self.settlement.as_deref_mut() {
            settlement.sanitize_public();
        }
        if let Some(folders) = self.folders.as_mut() {
            for folder in folders {
                folder.sanitize_public();
            }
        }

        // Heavy unused dependency graphs.
        self.connections = None;
        self.extra.clear();
    }
}

impl Settlement {
    pub fn sanitize_public(&mut self) {
        // Keep a non-empty placeholder head without exposing repository commit SHAs.
        self.head = Some("public".to_owned());
        self.release_replay = None;
        for folder in self.historical_folders.iter_mut().flatten() {
            folder.sanitize_public();
        }
        if let Some(timeline) = self.timeline.as_mut() {
            for frame in timeline {
                frame.extra.clear();
            }
        }
        self.extra.clear();
    }
}

impl Folder {
    pub fn sanitize_public(&mut self) {
        self.recent_commits = None;
        if let Some(children) = self.children.as_mut() {
            for child in children {
                child.extra.clear();
            }
        }
        if let Some(samples) = self.child_history.as_mut() {
            for sample in samples {
                for child in &mut sample.children {
                    child.extra.clear();
                }
                sample.extra.clear();
            }
        }
        self.extra.clear();
    }
}

impl Relation {
    pub fn sanitize_public(&mut self) {
        if let Some(forward) = self.forward.as_mut() {
            forward.files.clear();
            forward.extra.clear();
        }
        if let Some(reverse) = self.reverse.as_mut() {
            reverse.files.clear();
            reverse.extra.clear();
        }
        self.submodule_paths = None;
        self.extra.clear();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn public_snapshot_strips_local_paths_agents_ops_connections_and_relation_files() {
        let settlement_raw = json!({
            "head": "deadbeef1234567890abcdef1234567890abcdef",
            "totalCommits": 120,
            "totalLoc": 4500,
            "firstAt": "2026-01-01T00:00:00Z",
            "lastAt": "2026-12-15T00:00:00Z",
            "timeline": [{ "at": "2026-01-01T00:00:00Z", "total": 10 }]
        });
        let folders_raw = json!([{ "name": "src", "loc": 4500, "files": 12, "commits": 120 }]);
        let factory_raw = json!({
            "factory": "demo",
            "kind": "repo",
            "repoId": "github.com/the-open-engine/demo",
            "webUrl": "https://github.com/the-open-engine/demo",
            "repoRoot": "/Users/alice/repos/demo",
            "checkoutRoot": "/Users/alice/repos/demo",
            "branch": "feat/private-wip",
            "baseBranch": "main",
            "worktree": true,
            "active": true,
            "auto": true,
            "lastAgentActivityAt": "2026-12-15T11:30:00Z",
            "targets": ["other"],
            "diff": { "files": 2, "added": 10, "deleted": 3, "branch": "feat/private-wip" },
            "roster": [{ "step": "build" }],
            "lanes": [{ "lane": "main", "state": "running" }],
            "graphProfiles": [{ "name": "default", "graphId": "g1", "nodes": [], "edges": [] }],
            "runTimeline": [{ "id": "r1" }],
            "ledgerTimeline": [{ "id": "w1" }],
            "changeTimeline": [{ "proposal": "p1" }],
            "queueTimeline": [{ "id": "q1" }],
            "epicTimeline": [{ "id": "e1" }],
            "alertTimeline": [{ "id": "al1" }],
            "changes": [{ "proposal": "p1" }],
            "history": [{ "id": "h1" }],
            "categories": [{ "name": "bug", "total": 1, "delivered": 1, "bad": 0 }],
            "epics": [{ "id": "e1" }],
            "ownerAlerts": [{ "id": "al1" }],
            "lastDelivery": "2026-12-15T10:00:00Z",
            "connections": {
                "at": 1700000000,
                "edges": [{ "source": "src/a.rs", "target": "src/b.rs", "channel": "reference", "score": 1.0, "support": 2 }]
            },
            "settlement": settlement_raw,
            "folders": folders_raw
        });
        let raw = json!({
            "schemaVersion": 1,
            "at": "2026-12-15T12:00:00Z",
            "hostRevision": 42,
            "harnesses": [{
                "id": "claude",
                "name": "Claude",
                "label": "Claude",
                "style": { "color": "#111", "cloak": "#222", "glow": "#333" }
            }],
            "runDiscovery": { "state": "ready" },
            "markerDiagnostics": { "skipped": 1, "unmatched": 2 },
            "markers": [{ "id": "m1", "repo": "demo", "at": "2026-12-15T11:00:00Z", "kind": "note", "label": "local" }],
            "hiddenTargets": ["/Users/alice/secret-repo"],
            "expeditions": [{ "run": "r1", "title": "Private run", "attachedTo": "demo" }],
            "expeditionTimeline": [{ "run": "r1", "title": "Private run", "attachedTo": "demo" }],
            "externalAgents": [{ "id": "a1", "title": "Claude session", "attachedTo": "demo" }],
            "externalAgentTimeline": [{ "id": "a1", "title": "Claude session", "attachedTo": "demo" }],
            "factories": [factory_raw],
            "relations": [{
                "from": "demo",
                "to": "shared",
                "fromRepoId": "github.com/the-open-engine/demo",
                "toRepoId": "github.com/the-open-engine/shared",
                "grade": 2,
                "weight": 5,
                "kind": "reference",
                "mutual": true,
                "submodulePaths": ["vendor/shared"],
                "forward": { "count": 3, "files": ["src/secret.rs", "Cargo.toml"] },
                "reverse": { "count": 2, "files": ["docs/ref.md"] }
            }]
        });

        let (snap, bytes) = SnapshotData::publish_public(raw).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();

        assert!(!text.contains("/Users/alice"), "must not leak local paths");
        assert!(
            !text.contains("feat/private-wip"),
            "must not leak local branch"
        );
        assert!(
            !text.contains("src/secret.rs"),
            "must not leak relation file paths"
        );
        assert!(
            !text.contains("Private run"),
            "must not leak expedition titles"
        );
        assert!(
            !text.contains("Claude session"),
            "must not leak external agent sessions"
        );
        assert!(
            !text.contains("deadbeef"),
            "must not leak settlement head commit hash"
        );

        // Required top-level arrays remain valid JSON arrays.
        for key in [
            "expeditions",
            "expeditionTimeline",
            "externalAgents",
            "externalAgentTimeline",
        ] {
            assert_eq!(value[key], json!([]), "{key} must be []");
        }
        for key in [
            "harnesses",
            "runDiscovery",
            "markerDiagnostics",
            "markers",
            "hiddenTargets",
            "hostRevision",
        ] {
            assert!(value.get(key).is_none(), "{key} must be omitted");
        }
        assert_eq!(
            value["host"],
            json!({ "localActions": false, "village": false })
        );

        let factory = &value["factories"][0];
        assert_eq!(factory["factory"], "demo");
        assert_eq!(factory["targets"], json!([]));
        assert_eq!(factory["active"], json!(false));
        assert_eq!(factory["settlement"]["head"], "public");
        assert_eq!(factory["settlement"]["totalCommits"], 120);
        assert_eq!(factory["folders"][0]["name"], "src");
        for stripped in [
            "repoRoot",
            "checkoutRoot",
            "branch",
            "worktree",
            "diff",
            "connections",
            "roster",
            "lanes",
            "graphProfiles",
            "runTimeline",
            "ledgerTimeline",
            "changeTimeline",
            "queueTimeline",
            "epicTimeline",
            "alertTimeline",
            "changes",
            "history",
            "categories",
            "epics",
            "ownerAlerts",
            "lastDelivery",
            "lastAgentActivityAt",
            "auto",
        ] {
            assert!(
                factory.get(stripped).is_none(),
                "factory.{stripped} must be stripped"
            );
        }

        // Relation edges and counts survive while file path arrays are cleared.
        assert_eq!(snap.relations.len(), 1);
        let rel = &value["relations"][0];
        assert_eq!(rel["from"], "demo");
        assert_eq!(rel["to"], "shared");
        assert_eq!(rel["grade"], 2);
        assert_eq!(rel["forward"], json!({ "count": 3, "files": [] }));
        assert_eq!(rel["reverse"], json!({ "count": 2, "files": [] }));
        assert!(rel.get("submodulePaths").is_none());
    }

    #[test]
    fn public_snapshot_strips_commits_hashes_release_replay_and_nested_extras() {
        let release_replay = json!({
            "previousTag": "v0.1.0",
            "latestTag": "v0.2.0",
            "previousCommit": "1111111111111111111111111111111111111111",
            "latestCommit": "2222222222222222222222222222222222222222",
            "commits": [
                { "sha": "3333333333333333333333333333333333333333", "at": "2026-12-14T00:00:00Z" }
            ],
            "settlement": {
                "head": "2222222222222222222222222222222222222222",
                "totalCommits": 1
            },
            "folders": [{
                "name": "src",
                "loc": 4500,
                "files": 12,
                "commits": 1,
                "recentCommits": [{
                    "at": "2026-12-14T00:00:00Z",
                    "subject": "Secret release commit message",
                    "author": "Alice <alice@example.com>",
                    "sha": "4444444"
                }]
            }]
        });
        let settlement = json!({
            "head": "deadbeef1234567890abcdef1234567890abcdef",
            "totalCommits": 120,
            "totalLoc": 4500,
            "firstAt": "2026-01-01T00:00:00Z",
            "lastAt": "2026-12-15T00:00:00Z",
            "timeline": [{ "at": "2026-01-01T00:00:00Z", "total": 10, "extraSecret": "frame-secret" }],
            "releaseTags": "v0.1.0\tv0.2.0",
            "releaseReplay": release_replay
        });
        let folder = json!({
            "name": "src",
            "loc": 4500,
            "files": 12,
            "commits": 120,
            "firstAt": "2026-01-01T00:00:00Z",
            "tier": 2,
            "children": [{
                "name": "lib.rs",
                "path": "src/lib.rs",
                "loc": 4500,
                "files": 12,
                "extraChild": "child-secret"
            }],
            "childHistory": [{
                "total": 10,
                "extraSample": "sample-secret",
                "children": [{
                    "name": "lib.rs",
                    "path": "src/lib.rs",
                    "loc": 100,
                    "files": 1,
                    "extraHistChild": "hist-child-secret"
                }]
            }],
            "recentCommits": [
                {
                    "at": "2026-12-15T00:00:00Z",
                    "subject": "Confidential customer fix",
                    "author": "Alice <alice@example.com>",
                    "sha": "abcdef0123456789abcdef0123456789abcdef01"
                },
                {
                    "at": "2026-12-14T00:00:00Z",
                    "subject": "Internal hotfix",
                    "author": "Bob",
                    "sha": "9a8b7c6"
                }
            ]
        });
        let raw = json!({
            "schemaVersion": 1,
            "at": "2026-12-15T12:00:00Z",
            "expeditions": [],
            "expeditionTimeline": [],
            "externalAgents": [],
            "externalAgentTimeline": [],
            "relations": [],
            "factories": [{
                "factory": "demo",
                "kind": "repo",
                "settlement": settlement,
                "folders": [folder]
            }]
        });

        let (_snap, bytes) = SnapshotData::publish_public(raw).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();

        for secret in [
            "deadbeef1234567890abcdef1234567890abcdef",
            "deadbeef",
            "1111111111111111111111111111111111111111",
            "2222222222222222222222222222222222222222",
            "3333333333333333333333333333333333333333",
            "4444444",
            "abcdef0123456789abcdef0123456789abcdef01",
            "9a8b7c6",
            "Confidential customer fix",
            "Internal hotfix",
            "Secret release commit message",
            "alice@example.com",
            "releaseTags",
            "frame-secret",
            "child-secret",
            "sample-secret",
            "hist-child-secret",
        ] {
            assert!(
                !text.contains(secret),
                "public snapshot must not leak {secret:?}"
            );
        }

        let factory = &value["factories"][0];
        assert_eq!(factory["settlement"]["head"], "public");
        assert_eq!(factory["settlement"]["totalCommits"], 120);
        assert!(factory["settlement"].get("releaseReplay").is_none());
        assert!(factory["settlement"].get("releaseTags").is_none());
        assert_eq!(factory["folders"][0]["name"], "src");
        assert!(factory["folders"][0].get("recentCommits").is_none());
        assert!(factory["folders"][0].get("firstAt").is_none());
        assert!(factory["folders"][0].get("tier").is_none());
    }

    #[test]
    fn public_snapshot_redacts_factory_error_local_paths() {
        let raw = json!({
            "schemaVersion": 1,
            "at": "2026-12-15T12:00:00Z",
            "expeditions": [],
            "expeditionTimeline": [],
            "externalAgents": [],
            "externalAgentTimeline": [],
            "relations": [],
            "factories": [{
                "factory": "missing-repo",
                "kind": "repo",
                "error": "not a git repository: /Users/alice/private/missing-repo"
            }]
        });

        let (_snap, bytes) = SnapshotData::publish_public(raw).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();

        assert!(
            !text.contains("/Users/alice"),
            "error must not leak local paths"
        );
        assert!(
            !text.contains("not a git repository"),
            "error must replace private error details"
        );
        assert_eq!(value["factories"][0]["error"], "repository unavailable");
    }
}
