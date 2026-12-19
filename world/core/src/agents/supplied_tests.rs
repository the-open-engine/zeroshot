#![allow(clippy::unwrap_used)] // Shared synthetic provider fixtures.
use super::*;
use crate::{
    agents::{AgentFeed, AgentFeedPayload},
    error::Result,
    world::{WorldConfig, schema::WorkspaceState, snapshot_once, snapshot_public_once},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct Provider {
    name: &'static str,
    payload: AgentFeedPayload,
    calls: AtomicUsize,
}
impl AgentFeed for Provider {
    fn snapshot(&self) -> Result<AgentFeedPayload> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.payload.clone())
    }
    fn label(&self) -> String {
        self.name.into()
    }
}
fn provider(name: &'static str, payload: Value) -> Arc<Provider> {
    Arc::new(Provider {
        name,
        payload: serde_json::from_value(payload).unwrap(),
        calls: AtomicUsize::new(0),
    })
}
fn data() -> Value {
    json!({"factories":[
        {"factory":"remote", "repoId":"verified-repo", "webUrl":"https://forge.example/acme/repo"},
        {"factory":"other", "repoId":"other", "webUrl":"https://elsewhere.example/acme/repo"}
    ], "expeditionTimeline":[{"run":"run-1", "attachedTo":"remote"}],
    "externalAgents":[], "externalAgentTimeline":[], "harnesses":[]})
}

#[test]
fn agent_feeds_isolate_records_and_sources_and_merge_live_history_once() {
    let a = provider(
        "one",
        json!({"version":1,
            "harnesses":[{"id":"custom","name":"Custom Agent","label":"CA","style":{"color":"#123456","cloak":"#234567","glow":"#345678"}}],
            "agents":[{"id":"same","title":"Live","harness":"custom","attachedTo":"remote", "cwd":"/remote/never-probe", "spans":[[20,30]]}],
            "timeline":[{"id":"same","title":"Historical","spans":[[10,20]]},
                {"id":"same","title":"Historical","spans":[[10,20]]},
                {"id":"standalone","title":"Standalone"}, {"id":"","title":"bad"}, {"id":"bad","title":42}]
        }),
    );
    let b = provider(
        "two",
        json!({"version":1,"timeline":[{"id":"same","title":"Other provider", "webUrl":"git@forge.example:acme/repo.git"}]}),
    );
    let bad = provider(
        "invalid-version",
        json!({"version":2,"agents":[{"id":"private","title":"hidden"}]}),
    );
    let feeds = AgentFeedSet::from_feeds(vec![a.clone(), a.clone(), bad, b]);
    let contributions = AgentContributions::load(&feeds);
    assert_eq!(a.calls.load(Ordering::SeqCst), 1);
    assert_eq!(contributions.diagnostics.len(), 3);
    let mut data = data();
    contributions.append(&mut data, &[]);
    assert_eq!(items(&data["externalAgents"]).len(), 1);
    assert_eq!(items(&data["externalAgentTimeline"]).len(), 3);
    let live = &data["externalAgents"][0];
    assert_eq!(live["attachedTo"], "remote");
    assert_eq!(live["spans"], json!([[10, 30]]));
    assert_eq!(live["harness"], data["harnesses"][0]["id"]);
    assert_eq!(live["harnessStyle"]["name"], "CA");
    let standalone = items(&data["externalAgentTimeline"])
        .iter()
        .find(|r| r["sessionId"] == "standalone")
        .unwrap();
    assert!(standalone.get("attachedTo").is_none());
    assert_ne!(
        data["externalAgentTimeline"][0]["id"],
        data["externalAgentTimeline"][2]["id"]
    );
}

#[test]
fn agent_location_trails_merge_history_and_live_records_in_time_order() {
    let first = json!({"id":"same","title":"Earlier","spans":[[10,20]],
        "fileTrail":[[15,"docs/guide/a.md"],[10,"docs/guide/a.md"]],
        "workTrail":[[15,"docs/guide"],[10,"docs/guide"]]});
    let middle = json!({"id":"same","title":"Middle","spans":[[30,40]],
        "fileTrail":[[30,"lib/core/a.rs"],[15,"docs/guide/a.md"]],
        "workTrail":[[30,"lib/core"],[15,"docs/guide"]]});
    let live = json!({"id":"same","title":"Current","spans":[[100,110]],
        "fileTrail":[[100,"web/src/a.ts"],[30,"lib/core/a.rs"]],
        "workTrail":[[100,"web/src"],[30,"lib/core"]]});
    for reverse in [false, true] {
        let history = if reverse {
            vec![middle.clone(), first.clone()]
        } else {
            vec![first.clone(), middle.clone()]
        };
        let payload = json!({"version":1,"timeline":history,"agents":[live,
            {"id":"same","title":"Latest state","fileTrail":[],"workTrail":[]}]});
        let mut data = data();
        AgentContributions::load(&AgentFeedSet::none().with_feed(provider("one", payload)))
            .append(&mut data, &[]);
        for field in ["externalAgents", "externalAgentTimeline"] {
            assert_eq!(items(&data[field]).len(), 1);
            let session = &data[field][0];
            assert_eq!(session["spans"], json!([[10, 20], [30, 40], [100, 110]]));
            assert_eq!(
                session["fileTrail"],
                json!([
                    [10, "docs/guide/a.md"],
                    [15, "docs/guide/a.md"],
                    [30, "lib/core/a.rs"],
                    [100, "web/src/a.ts"]
                ]),
                "{field}, reverse={reverse}"
            );
            assert_eq!(
                session["workTrail"],
                json!([
                    [10, "docs/guide"],
                    [15, "docs/guide"],
                    [30, "lib/core"],
                    [100, "web/src"]
                ]),
                "{field}, reverse={reverse}"
            );
        }
    }
}

#[test]
fn agent_aliases_are_unique_and_explicit_links_do_not_fall_back() {
    let mut data = data();
    let resolve_row =
        |row: Value, data: &Value| resolve(&serde_json::from_value(row).unwrap(), data, &[]);
    for link in [
        json!({"attachedTo":"remote"}),
        json!({"attachedTo":"run-1"}),
        json!({"repoId":"verified-repo"}),
        json!({"webUrl":"ssh://git@forge.example/acme/repo.git"}),
    ] {
        assert_eq!(resolve_row(link, &data).unwrap()["factory"], "remote");
    }
    data["factories"].as_array_mut().unwrap().push(json!({"factory":"duplicate", "repoId":"verified-repo", "webUrl":"https://forge.example/acme/repo"}));
    assert!(resolve_row(json!({"repoId":"verified-repo"}), &data).is_none());
    assert!(resolve_row(json!({"webUrl":"https://forge.example/acme/repo"}), &data).is_none());
    assert!(
        resolve_row(
            json!({"repository":{"source":"missing","id":"repo"},"attachedTo":"remote"}),
            &data
        )
        .is_none()
    );
}

#[test]
fn agent_scoped_repository_and_run_links_reuse_authorized_identity_resolution() {
    let view: WorkspaceState = serde_json::from_value(json!({
        "scope":{"id":"authorized","sources":["provider","alias"]},
        "repositories":[{"id":{"source":"provider","id":"repo"},"label":"Remote"}],
        "runs":[{"id":{"source":"provider","id":"run"},"repository":{"source":"provider","id":"repo"}}],
        "aliases":[{"kind":"repository","alias":{"source":"alias","id":"repo"},"canonical":{"source":"provider","id":"repo"}}]
    })).unwrap();
    let mut data = data();
    crate::world::compatibility::append(&mut data, std::slice::from_ref(&view));
    let expected = data["factories"][2]["factory"].clone();
    for link in [
        json!({"repository":{"source":"alias","id":"repo"}}),
        json!({"run":{"source":"provider","id":"run"}}),
    ] {
        let mut row: AgentFeedSession = serde_json::from_value(link).unwrap();
        row.scope = Some("authorized".into());
        assert_eq!(
            resolve(&row, &data, std::slice::from_ref(&view)).unwrap()["factory"],
            expected
        );
        row.scope = Some("other".into());
        assert!(resolve(&row, &data, std::slice::from_ref(&view)).is_none());
    }
}

#[test]
fn agent_explicit_links_keep_unresolved_claims_across_scopes() {
    for scenario in [
        "available",
        "missing-owner",
        "conflicting-run",
        "conflicting-repository",
        "disagreement",
        "missing-alias",
        "unrelated",
        "foreign",
    ] {
        let mut views: Vec<WorkspaceState> = ["one", "two"].into_iter().map(|scope| {
            serde_json::from_value(json!({
                "scope":{"id":scope,"sources":["provider","alias"]},
                "repositories":[{"id":{"source":"provider","id":"repo"},"label":scope}],
                "runs":[{"id":{"source":"provider","id":"shared"},"repository":{"source":"provider","id":"repo"}}],
                "aliases":[
                    {"kind":"run","alias":{"source":"alias","id":"shared"},"canonical":{"source":"provider","id":"shared"}},
                    {"kind":"repository","alias":{"source":"alias","id":"repo"},"canonical":{"source":"provider","id":"repo"}}
                ]
            })).unwrap()
        }).collect();
        match scenario {
            "missing-owner" => views[1].repositories.clear(),
            "conflicting-run" => {
                let mut conflict = views[1].runs[0].clone();
                conflict.repository.as_mut().unwrap().id = "missing".into();
                views[1].runs.push(conflict);
            }
            "conflicting-repository" => {
                let mut conflict = views[1].repositories[0].clone();
                conflict.label = "conflicting".into();
                views[1].repositories.push(conflict);
            }
            "disagreement" => {
                let mut other = views[1].repositories[0].clone();
                other.id.id = "other".into();
                views[1].repositories.push(other);
                views[1].runs[0].repository.as_mut().unwrap().id = "other".into();
            }
            "missing-alias" => {
                views[1].aliases[0].canonical.id = "missing".into();
                views[1].aliases[1].canonical.id = "missing".into();
            }
            "unrelated" => {
                views[1].runs[0].id.id = "unrelated".into();
                views[1].repositories[0].id.id = "unrelated".into();
                views[1].runs[0].repository.as_mut().unwrap().id = "unrelated".into();
                views[1].aliases.clear();
            }
            "foreign" => views[1].scope.sources.clear(),
            _ => {}
        }
        for _ in 0..2 {
            let mut data = data();
            crate::world::compatibility::append(&mut data, &views);
            for (source, mut link) in ["provider", "alias"].into_iter().flat_map(|source| [
                (source, json!({"run":{"source":source,"id":"shared"}})),
                (source, json!({"repository":{"source":source,"id":"repo"}})),
                (source, json!({"run":{"source":source,"id":"shared"},"repository":{"source":source,"id":"repo"}})),
            ]) {
                    for field in ["run", "repository"] {
                        if let Some(id) = link[field].as_object_mut() {
                            id.insert("evidence".into(), json!({"private":"link metadata"}));
                        }
                    }
                    for scope in [None, Some("one"), Some("two")] {
                        let mut row: AgentFeedSession =
                            serde_json::from_value(link.clone()).unwrap();
                        row.scope = scope.map(str::to_owned);
                        let expected = match scope {
                            Some("one") => Some("one"),
                            Some("two")
                                if scenario == "available"
                                    || scenario == "missing-alias" && source == "provider"
                                    || scenario == "conflicting-run" && link["run"].is_null() =>
                            {
                                Some("two")
                            }
                            Some("two")
                                if scenario == "disagreement"
                                    && (link["run"].is_null() || link["repository"].is_null()) =>
                            {
                                Some("two")
                            }
                            None if matches!(scenario, "unrelated" | "foreign") => Some("one"),
                            _ => None,
                        };
                        let actual = resolve(&row, &data, &views)
                            .map(|r| r["factory"].as_str().unwrap().to_owned());
                        let expected = expected.map(|scope| {
                            let view = views.iter().find(|v| v.scope.id == scope).unwrap();
                            let index = usize::from(
                                scenario == "disagreement"
                                    && scope == "two"
                                    && link["repository"].is_null(),
                            );
                            token(view, "repository", &view.repositories[index].id)
                        });
                        assert_eq!(actual, expected, "{scenario}, {link}, scope: {scope:?}");
                    }
            }
            views.reverse();
        }
    }
}

#[test]
fn agent_explicit_repository_claims_follow_aliases_before_checking_availability() {
    for (hops, state) in
        (0..=2).flat_map(|hops| ["available", "missing", "conflicting"].map(|state| (hops, state)))
    {
        let mut views: Vec<WorkspaceState> = ["one", "two"].into_iter().map(|scope| {
            serde_json::from_value(json!({
                "scope":{"id":scope,"sources":["provider","alias"]},
                "repositories":[{"id":{"source":"provider","id":"repo"},"label":scope}],
                "runs":[{"id":{"source":"provider","id":"run"},"repository":{"source":"provider","id":"repo"}}]
            })).unwrap()
        }).collect();
        if hops > 0 {
            views[1].runs[0].repository =
                Some(serde_json::from_value(json!({"source":"alias","id":"old"})).unwrap());
            views[1].aliases = serde_json::from_value(json!([
                {"kind":"repository","alias":{"source":"alias","id":"old"},"canonical":{"source":"provider","id":"repo"}}
            ])).unwrap();
        }
        if hops == 2 {
            views[1].aliases[0].canonical =
                serde_json::from_value(json!({"source":"alias","id":"middle"})).unwrap();
            views[1].aliases.push(serde_json::from_value(json!({
                "kind":"repository","alias":{"source":"alias","id":"middle"},"canonical":{"source":"provider","id":"repo"}
            })).unwrap());
        }
        if state == "missing" {
            views[1].repositories.clear();
        } else if state == "conflicting" {
            let mut conflict = views[1].repositories[0].clone();
            conflict.label = "Conflicting owner".into();
            views[1].repositories.push(conflict);
        }
        for _ in 0..2 {
            let mut data = data();
            crate::world::compatibility::append(&mut data, &views);
            for scope in [None, Some("one"), Some("two")] {
                let row: AgentFeedSession = serde_json::from_value(json!({
                    "scope":scope,"repository":{"source":"provider","id":"repo"}
                }))
                .unwrap();
                let expected = scope
                    .filter(|s| *s == "one" || state == "available")
                    .map(|s| {
                        let view = views.iter().find(|v| v.scope.id == s).unwrap();
                        token(view, "repository", &view.repositories[0].id)
                    });
                let actual =
                    resolve(&row, &data, &views).map(|r| r["factory"].as_str().unwrap().to_owned());
                assert_eq!(actual, expected, "{hops} hops, {state}, scope: {scope:?}");
            }
            views.reverse();
        }
    }
}

#[test]
fn agent_native_references_keep_unavailable_endpoints_ambiguous() {
    let fields = [
        ("runs", "repository", false),
        ("sessions", "repository", false),
        ("artifacts", "repository", false),
        ("work", "repository", false),
        ("eligibility", "repository", false),
        ("repositoryRelations", "from", false),
        ("repositoryRelations", "to", false),
        ("runs", "parent", true),
        ("executions", "run", true),
        ("sessions", "run", true),
        ("artifacts", "run", true),
        ("work", "runs", true),
    ];
    for ((field, reference, run), state, aliased) in fields.into_iter().flat_map(|field| {
        ["missing", "available", "unrelated", "foreign"]
            .into_iter()
            .flat_map(move |state| [false, true].map(|aliased| (field, state, aliased)))
    }) {
        let kind = if run { "run" } else { "repository" };
        let target = json!({"source":"provider","id":if run { "shared" } else { "repo" }});
        let mut views = ["one", "two"].map(|scope| json!({
            "scope":{"id":scope,"sources":["provider","alias"]},
            "repositories":[{"id":{"source":"provider","id":"repo"},"label":scope}],
            "runs":[{"id":{"source":"provider","id":"shared"},"repository":{"source":"provider","id":"repo"}}]
        }));
        views[1]["repositories"] = json!([]);
        views[1]["runs"] = json!([]);
        let mut endpoint = target.clone();
        if state == "unrelated" {
            endpoint["id"] = json!("other");
        }
        let mut claim = endpoint.clone();
        if aliased {
            claim = json!({"source":"alias","id":"old"});
            views[1]["aliases"] = json!([{"kind":kind,"alias":claim,"canonical":endpoint}]);
        }
        let entity = json!({"source":"provider","id":"claim"});
        let mut record = json!({"id":entity,"title":"Claim","node":"worker"});
        if field == "eligibility" {
            record = json!({"factory":entity});
        }
        if field == "repositoryRelations" {
            record = json!({"from":entity,"to":entity,"kind":"reference"});
        }
        record[reference] = if reference == "runs" {
            json!([claim])
        } else {
            claim
        };
        views[1][field] = json!([record]);
        if state == "available" {
            views[1]["repositories"] = views[0]["repositories"].clone();
            views[1]["repositories"][0]["label"] = json!("two");
            if run {
                let available = views[0]["runs"][0].clone();
                views[1]["runs"].as_array_mut().unwrap().push(available);
            }
        }
        if state == "foreign" {
            views[1]["scope"]["sources"] = json!([]);
        }
        let mut views: Vec<WorkspaceState> = views
            .into_iter()
            .map(|v| serde_json::from_value(v).unwrap())
            .collect();
        for _ in 0..2 {
            let mut data = data();
            crate::world::compatibility::append(&mut data, &views);
            let explicit = json!({kind:target});
            let links =
                std::iter::once(explicit).chain(run.then(|| json!({"attachedTo":"shared"})));
            for (link, scope) in links.flat_map(|link| {
                [None, Some("one"), Some("two")].map(move |scope| (link.clone(), scope))
            }) {
                let mut row: AgentFeedSession = serde_json::from_value(link.clone()).unwrap();
                row.scope = scope.map(str::to_owned);
                let expected = match scope {
                    Some("one") => Some("one"),
                    Some("two") if state == "available" => Some("two"),
                    None if state == "unrelated" || state == "foreign" => Some("one"),
                    _ => None,
                }
                .map(|scope| {
                    let view = views.iter().find(|v| v.scope.id == scope).unwrap();
                    token(view, "repository", &view.repositories[0].id)
                });
                let actual =
                    resolve(&row, &data, &views).map(|r| r["factory"].as_str().unwrap().to_owned());
                assert_eq!(
                    actual, expected,
                    "{field}.{reference}, {state}, alias: {aliased}, {link}, scope: {scope:?}"
                );
            }
            views.reverse();
        }
    }
}

#[test]
fn agent_native_run_aliases_reuse_authorized_links_and_require_a_unique_owner() {
    let mut view: WorkspaceState = serde_json::from_value(json!({
        "scope":{"id":"authorized","sources":["provider","other","alias"]},
        "repositories":[
            {"id":{"source":"provider","id":"repo"},"label":"Remote"},
            {"id":{"source":"other","id":"repo"},"label":"Other"}
        ],
        "runs":[
            {"id":{"source":"provider","id":"native-run"},"repository":{"source":"provider","id":"repo"}},
            {"id":{"source":"provider","id":"shared"},"repository":{"source":"provider","id":"repo"}},
            {"id":{"source":"other","id":"shared"},"repository":{"source":"other","id":"repo"}},
            {"id":{"source":"provider","id":"same-owner"},"repository":{"source":"provider","id":"repo"}},
            {"id":{"source":"other","id":"same-owner"},"repository":{"source":"provider","id":"repo"}},
            {"id":{"source":"provider","id":"conflict"},"repository":{"source":"provider","id":"repo"}},
            {"id":{"source":"provider","id":"conflict"},"repository":{"source":"other","id":"repo"}},
            {"id":{"source":"foreign","id":"foreign-run"},"repository":{"source":"provider","id":"repo"}},
            {"id":{"source":"provider","id":"missing-repo"},"repository":{"source":"provider","id":"missing"}}
        ],
        "aliases":[{"kind":"run","alias":{"source":"alias","id":"old-run"},"canonical":{"source":"provider","id":"native-run"}}]
    })).unwrap();
    let remote = token(&view, "repository", &view.repositories[0].id);
    let other = token(&view, "repository", &view.repositories[1].id);
    for _ in 0..2 {
        let mut data = data();
        crate::world::compatibility::append(&mut data, std::slice::from_ref(&view));
        for (link, expected) in [
            (json!({"attachedTo":"native-run"}), Some(&remote)),
            (json!({"attachedTo":"old-run"}), Some(&remote)),
            (json!({"attachedTo":"same-owner"}), Some(&remote)),
            (json!({"attachedTo":"shared"}), None),
            (
                json!({"attachedTo":"shared","repoId":remote}),
                Some(&remote),
            ),
            (json!({"attachedTo":"shared","repoId":other}), Some(&other)),
            (json!({"attachedTo":"native-run","repoId":other}), None),
            (json!({"attachedTo":"native-run","scope":"foreign"}), None),
            (json!({"attachedTo":"conflict"}), None),
            (json!({"attachedTo":"foreign-run"}), None),
            (json!({"attachedTo":"missing-repo"}), None),
            (
                json!({"attachedTo":"native-run","run":{"source":"foreign","id":"native-run"}}),
                None,
            ),
        ] {
            let row = serde_json::from_value(link.clone()).unwrap();
            assert_eq!(
                resolve(&row, &data, std::slice::from_ref(&view))
                    .and_then(|e| e["repoId"].as_str().map(str::to_owned)),
                expected.cloned(),
                "{link}"
            );
        }
        view.runs.reverse();
    }
    let mut second = view.clone();
    second.scope.id = "second".into();
    let second_repo = token(&second, "repository", &second.repositories[0].id);
    let views = [view, second];
    let mut data = data();
    crate::world::compatibility::append(&mut data, &views);
    for (scope, expected) in [
        (None, None),
        (Some("authorized"), Some(remote)),
        (Some("second"), Some(second_repo)),
    ] {
        let row = serde_json::from_value(json!({"attachedTo":"native-run","scope":scope})).unwrap();
        assert_eq!(
            resolve(&row, &data, &views).and_then(|e| e["repoId"].as_str().map(str::to_owned)),
            expected
        );
    }
}

#[test]
fn agent_native_run_aliases_keep_unresolved_claims_when_checking_uniqueness() {
    for scenario in [
        "available",
        "same-owner",
        "missing-owner",
        "conflicting-run",
        "missing-alias",
        "conflicting-alias",
        "foreign",
    ] {
        let mut value = json!({
            "scope":{"id":"authorized","sources":["one","two","alias"]},
            "repositories":[
                {"id":{"source":"one","id":"repo"},"label":"One"},
                {"id":{"source":"two","id":"repo"},"label":"Two"}
            ],
            "runs":[
                {"id":{"source":"one","id":"shared"},"repository":{"source":"one","id":"repo"}},
                {"id":{"source":"two","id":"shared"},"repository":{"source":"two","id":"repo"}}
            ],
            "aliases":[]
        });
        match scenario {
            "same-owner" => value["runs"][1]["repository"]["source"] = json!("one"),
            "missing-owner" => {
                value["repositories"].as_array_mut().unwrap().pop();
            }
            "conflicting-run" => {
                value["runs"].as_array_mut().unwrap().push(json!({"id":{"source":"two","id":"shared"},"repository":{"source":"one","id":"repo"}}));
            }
            "missing-alias" | "conflicting-alias" => {
                value["runs"][1]["id"]["id"] = json!("other");
                value["aliases"] = json!([{"kind":"run","alias":{"source":"alias","id":"shared"},"canonical":{"source":"two","id":"missing"}}]);
                if scenario == "conflicting-alias" {
                    value["aliases"][0]["canonical"]["id"] = json!("other");
                    value["aliases"].as_array_mut().unwrap().push(json!({"kind":"run","alias":{"source":"alias","id":"shared"},"canonical":{"source":"one","id":"shared"}}));
                }
            }
            "foreign" => value["runs"][1]["id"]["source"] = json!("foreign"),
            _ => {}
        }
        let mut view: WorkspaceState = serde_json::from_value(value).unwrap();
        for _ in 0..2 {
            let mut data = data();
            crate::world::compatibility::append(&mut data, std::slice::from_ref(&view));
            let owner = token(&view, "repository", &view.repositories[0].id);
            for constrained in [false, true] {
                let mut row: AgentFeedSession =
                    serde_json::from_value(json!({"attachedTo":"shared"})).unwrap();
                if constrained {
                    row.agent.repo_id = Some(owner.clone());
                }
                let expected = matches!(scenario, "same-owner" | "foreign")
                    || scenario == "available" && constrained;
                assert_eq!(
                    resolve(&row, &data, std::slice::from_ref(&view)).is_some(),
                    expected,
                    "{scenario}, repo constraint: {constrained}"
                );
            }
            let scoped =
                serde_json::from_value(json!({"run":{"source":"one","id":"shared"}})).unwrap();
            assert_eq!(
                resolve(&scoped, &data, std::slice::from_ref(&view)).unwrap()["factory"],
                owner
            );
            view.runs.reverse();
            view.aliases.reverse();
        }
    }
}

#[test]
fn agent_projected_run_aliases_keep_unresolved_owner_claims() {
    for scenario in ["available", "missing-owner", "mismatched-owner"] {
        let mut data = data();
        data["expeditionTimeline"] = json!([
            {"run":"opaque-one","origin":{"source":"one","id":"shared"},"attachedTo":"remote","repoId":"verified-repo"},
            {"run":"opaque-two","origin":{"source":"two","id":"shared"},"attachedTo":"other","repoId":"other"}
        ]);
        if scenario == "missing-owner" {
            data["factories"].as_array_mut().unwrap().pop();
        }
        if scenario == "mismatched-owner" {
            data["expeditionTimeline"][1]["repoId"] = json!("missing");
        }
        for _ in 0..2 {
            for constrained in [false, true] {
                let mut row: AgentFeedSession =
                    serde_json::from_value(json!({"attachedTo":"shared"})).unwrap();
                if constrained {
                    row.agent.repo_id = Some("verified-repo".into());
                }
                assert_eq!(
                    resolve(&row, &data, &[]).is_some(),
                    scenario == "available" && constrained,
                    "{scenario}, repo constraint: {constrained}"
                );
            }
            let scoped =
                serde_json::from_value(json!({"run":{"source":"one","id":"shared"}})).unwrap();
            assert_eq!(resolve(&scoped, &data, &[]).unwrap()["factory"], "remote");
            let mut collision = data.clone();
            for run in collision["expeditionTimeline"].as_array_mut().unwrap() {
                run["origin"]["source"] = json!("one");
            }
            assert!(resolve(&scoped, &collision, &[]).is_none());
            data["expeditionTimeline"].as_array_mut().unwrap().reverse();
        }
    }
}

#[test]
fn agent_public_export_never_invokes_injected_feeds() {
    let dir = tempfile::tempdir().unwrap();
    let feed = provider(
        "private",
        json!({"version":1,"agents":[{"id":"private","title":"secret"}]}),
    );
    let config =
        WorldConfig::new(dir.path()).agent_feeds(AgentFeedSet::none().with_feed(feed.clone()));
    let public = snapshot_public_once(&config);
    assert!(items(&public["externalAgents"]).is_empty());
    assert_eq!(feed.calls.load(Ordering::SeqCst), 0);
    let snapshot = snapshot_once(&config, Some(vec![]));
    assert_eq!(items(&snapshot["externalAgents"]).len(), 1);
    assert_eq!(feed.calls.load(Ordering::SeqCst), 1);
    crate::world::WorldSnapshot::from_value(snapshot).unwrap();
}

#[test]
fn agent_live_explicit_identity_overrides_historical_compatibility_attachment() {
    let feed = provider(
        "one",
        json!({"version":1,
            "timeline":[{"id":"same","title":"Historical","attachedTo":"remote"}],
            "agents":[{"id":"same","title":"Live","repository":{"source":"missing","id":"repo"}}]
        }),
    );
    let mut data = data();
    AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
    assert!(data["externalAgents"][0].get("attachedTo").is_none());
    assert!(data["externalAgentTimeline"][0].get("attachedTo").is_none());
}

#[test]
fn agent_scoped_run_links_distinguish_run_feed_origins_without_checkouts() {
    let mut data = data();
    data["expeditionTimeline"] = json!([
        {"run":"opaque-one","origin":{"source":"one","id":"shared"},"attachedTo":"remote","repoId":"verified-repo"},
        {"run":"opaque-two","origin":{"source":"two","id":"shared"},"attachedTo":"other","repoId":"other"}
    ]);
    let row: AgentFeedSession =
        serde_json::from_value(json!({"run":{"source":"two","id":"shared"}})).unwrap();
    assert_eq!(resolve(&row, &data, &[]).unwrap()["factory"], "other");
}

#[test]
fn agent_original_run_aliases_require_an_unambiguous_repository_owner() {
    let mut data = data();
    data["expeditionTimeline"] = json!([
        {"run":"opaque-one","origin":{"source":"one","id":"shared"},"attachedTo":"remote","repoId":"verified-repo"},
        {"run":"opaque-two","origin":{"source":"two","id":"shared"},"attachedTo":"other","repoId":"other"},
        {"run":"opaque-unique","origin":{"source":"two","id":"unique"},"attachedTo":"other","repoId":"other"},
        {"run":"opaque-mismatch","origin":{"source":"one","id":"mismatch"},"attachedTo":"remote","repoId":"other"}
    ]);
    for _ in 0..2 {
        for (link, expected) in [
            (json!({"attachedTo":"unique"}), Some("other")),
            (json!({"attachedTo":"opaque-one"}), Some("verified-repo")),
            (json!({"attachedTo":"shared"}), None),
            (
                json!({"attachedTo":"shared","repoId":"verified-repo"}),
                Some("verified-repo"),
            ),
            (
                json!({"attachedTo":"shared","repoId":"other"}),
                Some("other"),
            ),
            (
                json!({"attachedTo":"unique","repoId":"verified-repo"}),
                None,
            ),
            (json!({"attachedTo":"mismatch"}), None),
            (
                json!({"run":{"source":"one","id":"shared"}}),
                Some("verified-repo"),
            ),
            (
                json!({"run":{"source":"missing","id":"shared"},"attachedTo":"unique"}),
                None,
            ),
        ] {
            let row = serde_json::from_value(link.clone()).unwrap();
            assert_eq!(
                resolve(&row, &data, &[]).and_then(|e| e["repoId"].as_str().map(str::to_owned)),
                expected.map(str::to_owned),
                "{link}"
            );
        }
        data["factories"].as_array_mut().unwrap().reverse();
        data["expeditionTimeline"].as_array_mut().unwrap().reverse();
    }
}

#[test]
fn agent_span_only_history_has_replay_bounds_and_live_evidence_reopens_the_session() {
    let feed = provider(
        "one",
        json!({"version":1,
            "timeline":[
                {"id":"ended","title":"History","spans":[[20,40],[10,30],[20,40]]},
                {"id":"live","title":"Old history","endedAt":"2026-01-01T00:00:00Z","spans":[[10,20]]}
            ],
            "agents":[{"id":"live","title":"Resumed","spans":[[30,40]]}]
        }),
    );
    let mut data = data();
    AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
    let history = items(&data["externalAgentTimeline"])
        .iter()
        .find(|r| r["sessionId"] == "ended")
        .unwrap();
    assert_eq!(history["spans"], json!([[10, 40]]));
    assert_eq!(history["startedMs"], 10);
    assert_eq!(history["endedMs"], 40);
    let live = &data["externalAgents"][0];
    assert_eq!(live["startedMs"], 10);
    assert_eq!(live["spans"], json!([[10, 20], [30, 40]]));
    assert!(live.get("endedAt").is_none());
    assert!(live.get("endedMs").is_none());
}

#[test]
fn agent_aliases_resolve_repository_owners_independently_of_factory_order() {
    let factories = vec![
        json!({"factory":"app","repoId":"repo-one","webUrl":"https://forge.example/one/app"}),
        json!({"factory":"app","repoId":"repo-two","webUrl":"https://forge.example/two/app"}),
    ];
    for rows in [factories.clone(), factories.into_iter().rev().collect()] {
        let data = json!({"factories":rows,"expeditionTimeline":[
            {"run":"run-two","attachedTo":"app","repoId":"repo-two"}
        ]});
        for (link, expected) in [
            (json!({"attachedTo":"app"}), None),
            (
                json!({"attachedTo":"app","repoId":"repo-two"}),
                Some("repo-two"),
            ),
            (json!({"attachedTo":"app","repoId":"missing"}), None),
            (json!({"attachedTo":"run-two"}), Some("repo-two")),
            (json!({"attachedTo":"run-two","repoId":"repo-one"}), None),
            (
                json!({"webUrl":"https://forge.example/two/app"}),
                Some("repo-two"),
            ),
        ] {
            let row = serde_json::from_value(link.clone()).unwrap();
            assert_eq!(
                resolve(&row, &data, &[]).and_then(|e| e["repoId"].as_str().map(str::to_owned)),
                expected.map(str::to_owned),
                "{link} with factories {:?}",
                data["factories"]
            );
        }
    }
}

#[test]
fn agent_explicit_ends_bound_observations_in_every_supported_time_field() {
    let mut timeline = vec![];
    for field in ["endedAt", "ended", "endedMs"] {
        let mut row = json!({"id":field,"title":"Ended session","spans":[[10,20]],
            "observations":[{"atMs":30,"state":"working"},{"atMs":10,"state":"working"},
                {"atMs":20,"state":"working"}]});
        row[field] = if field == "endedMs" {
            json!(20)
        } else {
            json!("1970-01-01T00:00:00.020Z")
        };
        timeline.push(row);
    }
    let feed = provider("one", json!({"version":1,"timeline":timeline}));
    let mut data = data();
    AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
    for row in items(&data["externalAgentTimeline"]) {
        assert_eq!(row["endedMs"], 20);
        assert_eq!(
            row["observations"],
            json!([
                {"atMs":10,"state":"working"},{"atMs":20,"state":"stopped"}
            ])
        );
    }
}

#[test]
fn agent_live_spans_reopen_stopped_observations_and_preserve_history() {
    let feed = provider(
        "one",
        json!({"version":1,
            "timeline":[
                {"id":"resumed","title":"Historical","spans":[[10,20]],"endedMs":20,
                    "observations":[{"atMs":10,"state":"working","file":"old.rs"}]},
                {"id":"overlap","title":"Historical","spans":[[10,20]],
                    "observations":[{"atMs":10,"state":"working"},{"atMs":20,"state":"stopped"}]}
            ],
            "agents":[
                {"id":"resumed","title":"Live","spans":[[30,40]],
                    "observations":[{"atMs":35,"state":"idle","file":"new.rs"}]},
                {"id":"overlap","title":"Live","spans":[[15,30]]}
            ]
        }),
    );
    let mut data = data();
    AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
    let resumed = items(&data["externalAgentTimeline"])
        .iter()
        .find(|row| row["sessionId"] == "resumed")
        .unwrap();
    assert_eq!(
        resumed["observations"],
        json!([
            {"atMs":10,"state":"working","file":"old.rs"},
            {"atMs":20,"state":"stopped"},
            {"atMs":30,"state":"working"},
            {"atMs":35,"state":"idle","file":"new.rs"}
        ])
    );
    assert!(resumed.get("endedMs").is_none());
    let overlap = items(&data["externalAgentTimeline"])
        .iter()
        .find(|row| row["sessionId"] == "overlap")
        .unwrap();
    assert_eq!(
        overlap["observations"],
        json!([{"atMs":10,"state":"working"}])
    );
}

#[test]
fn agent_grouped_history_reconciles_stops_and_preserves_the_final_explicit_end() {
    for span_end in [40, 50] {
        let timeline = vec![
            json!({"id":"same","title":"Earlier","startedMs":10,
                "endedAt":"1970-01-01T00:00:00.020Z","spans":[[10,20]]}),
            json!({"id":"same","title":"Later","startedMs":10,
                "endedMs":40,"spans":[[10,span_end]]}),
        ];
        for rows in [timeline.clone(), timeline.into_iter().rev().collect()] {
            let feed = provider("one", json!({"version":1,"timeline":rows}));
            let mut data = data();
            AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
            let rows = items(&data["externalAgentTimeline"]);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["endedMs"], 40);
            assert_eq!(rows[0]["spans"], json!([[10, 40]]));
            assert_eq!(
                rows[0]["observations"],
                json!([{"atMs":40,"state":"stopped"}])
            );
            assert!(rows[0].get("endedAt").is_none());
        }
    }
    let feed = provider(
        "one",
        json!({"version":1,"timeline":[
            {"id":"same","title":"Earlier","spans":[[10,20]],"endedMs":20},
            {"id":"same","title":"Later","spans":[[30,40]],"endedMs":40}
        ]}),
    );
    let mut data = data();
    AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
    assert_eq!(
        data["externalAgentTimeline"][0]["observations"],
        json!([
            {"atMs":20,"state":"stopped"},{"atMs":30,"state":"working"},
            {"atMs":40,"state":"stopped"}
        ])
    );
}

#[test]
fn agent_grouped_history_keeps_later_span_only_work_in_either_record_order() {
    for span_end in [40, 50] {
        for explicit_end in [false, true] {
            let mut later = json!({"id":"same","title":"Later","spans":[[30,span_end]]});
            if explicit_end {
                later["endedMs"] = json!(40);
            }
            let timeline = vec![
                json!({"id":"same","title":"Earlier","spans":[[10,20]],"endedMs":20,
                    "observations":[{"atMs":10,"state":"working"}]}),
                later,
            ];
            for rows in [timeline.clone(), timeline.into_iter().rev().collect()] {
                let feed = provider("one", json!({"version":1,"timeline":rows}));
                let mut data = data();
                AgentContributions::load(&AgentFeedSet::none().with_feed(feed))
                    .append(&mut data, &[]);
                let rows = items(&data["externalAgentTimeline"]);
                let end = if explicit_end { 40 } else { span_end };
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["startedMs"], 10);
                assert_eq!(rows[0]["endedMs"], end);
                assert_eq!(rows[0]["spans"], json!([[10, 20], [30, end]]));
                assert_eq!(
                    rows[0]["observations"],
                    json!([
                        {"atMs":10,"state":"working"},{"atMs":20,"state":"stopped"},
                        {"atMs":30,"state":"working"},{"atMs":end,"state":"stopped"}
                    ])
                );
                assert!(items(&data["externalAgents"]).is_empty());
            }
        }
    }
}

#[test]
fn agent_historical_records_bound_their_own_spans_and_observations_before_merging() {
    for overlong_spans in [false, true] {
        for stale_observations in [false, true] {
            let mut earlier = json!({"id":"same","title":"Earlier","startedMs":10,
                "endedMs":20,"spans":if overlong_spans {json!([[10,50],[25,30]])} else {json!([[10,20]])},
                "observations":[{"atMs":10,"state":"working"}]});
            if stale_observations {
                earlier["observations"].as_array_mut().unwrap().extend([
                    json!({"atMs":20,"state":"working"}),
                    json!({"atMs":25,"state":"working"}),
                    json!({"atMs":30,"state":"needs_input"}),
                    json!({"atMs":45,"state":"idle"}),
                ]);
            }
            for explicit_end in [false, true] {
                let mut later = json!({"id":"same","title":"Later","spans":[[30,40]]});
                if explicit_end {
                    later["endedMs"] = json!(40);
                }
                let timeline = vec![earlier.clone(), later];
                for rows in [timeline.clone(), timeline.into_iter().rev().collect()] {
                    let feed = provider("one", json!({"version":1,"timeline":rows}));
                    let mut data = data();
                    AgentContributions::load(&AgentFeedSet::none().with_feed(feed))
                        .append(&mut data, &[]);
                    let rows = items(&data["externalAgentTimeline"]);
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0]["spans"], json!([[10, 20], [30, 40]]));
                    assert_eq!(rows[0]["startedMs"], 10);
                    assert_eq!(rows[0]["endedMs"], 40);
                    assert_eq!(
                        rows[0]["observations"],
                        json!([
                            {"atMs":10,"state":"working"},{"atMs":20,"state":"stopped"},
                            {"atMs":30,"state":"working"},{"atMs":40,"state":"stopped"}
                        ])
                    );
                }
            }
        }
    }
}

#[test]
fn agent_single_live_record_reconciles_stops_and_resumed_spans() {
    let feed = provider(
        "one",
        json!({"version":1,"agents":[
            {"id":"gap","title":"Resumed","startedMs":10,"state":"working",
                "spans":[[10,20],[30,40]],
                "observations":[{"atMs":10,"state":"working"},{"atMs":20,"state":"stopped"}]},
            {"id":"overlap","title":"Continuing","startedMs":10,"state":"working",
                "spans":[[10,40]],
                "observations":[{"atMs":10,"state":"working"},{"atMs":20,"state":"stopped"}]}
        ]}),
    );
    let mut data = data();
    AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
    let rows = items(&data["externalAgentTimeline"]);
    assert_eq!(rows.len(), 2);
    let gap = rows.iter().find(|row| row["sessionId"] == "gap").unwrap();
    assert_eq!(
        gap["observations"],
        json!([
            {"atMs":10,"state":"working"},{"atMs":20,"state":"stopped"},
            {"atMs":30,"state":"working"}
        ])
    );
    assert!(gap.get("endedMs").is_none());
    let overlap = rows
        .iter()
        .find(|row| row["sessionId"] == "overlap")
        .unwrap();
    assert_eq!(
        overlap["observations"],
        json!([{"atMs":10,"state":"working"}])
    );
}

#[test]
fn agent_inferred_historical_ends_bound_observations_without_ending_live_sessions() {
    let row = json!({"id":"same","title":"Working","spans":[[10,20]],
        "observations":[{"atMs":10,"state":"working"},{"atMs":30,"state":"working"}]});
    for live in [false, true] {
        let mut payload = json!({"version":1});
        payload[if live { "agents" } else { "timeline" }] = json!([row]);
        let mut data = data();
        AgentContributions::load(&AgentFeedSet::none().with_feed(provider("one", payload)))
            .append(&mut data, &[]);
        let session = &data["externalAgentTimeline"][0];
        assert_eq!(session["startedMs"], 10);
        if live {
            assert!(session.get("endedMs").is_none());
            assert_eq!(session["observations"], row["observations"]);
        } else {
            assert_eq!(session["endedMs"], 20);
            assert_eq!(
                session["observations"],
                json!([
                    {"atMs":10,"state":"working"},{"atMs":20,"state":"stopped"}
                ])
            );
        }
    }
}

#[test]
fn agent_grouped_starts_preserve_earlier_spans_across_time_fields_and_live_history() {
    use crate::traces::timestamps::parse_ms;
    for first_field in ["startedAt", "started", "startedMs"] {
        for later_field in ["startedAt", "started", "startedMs"] {
            let mut first = json!({"id":"same","title":"Earlier","spans":[[10,20]],"endedMs":20});
            let mut later = json!({"id":"same","title":"Later","spans":[[30,40]],"endedMs":40});
            first[first_field] = if first_field == "startedMs" {
                json!(10)
            } else {
                json!("1970-01-01T00:00:00.010Z")
            };
            later[later_field] = if later_field == "startedMs" {
                json!(30)
            } else {
                json!("1970-01-01T00:00:00.030Z")
            };
            for (timeline, agents) in [
                (vec![first.clone(), later.clone()], vec![]),
                (vec![later.clone(), first.clone()], vec![]),
                (vec![first.clone()], vec![later.clone()]),
                (vec![later.clone()], vec![first.clone()]),
            ] {
                let live = !agents.is_empty();
                let feed = provider(
                    "one",
                    json!({"version":1,"timeline":timeline,"agents":agents}),
                );
                let mut data = data();
                AgentContributions::load(&AgentFeedSet::none().with_feed(feed))
                    .append(&mut data, &[]);
                let rows = items(&data["externalAgentTimeline"]);
                assert_eq!(rows.len(), 1);
                let session = &rows[0];
                assert_eq!(
                    session["startedMs"], 10,
                    "{first_field}, {later_field}, live={live}"
                );
                for field in ["startedAt", "started"] {
                    if let Some(value) = session.get(field) {
                        assert_eq!(parse_ms(value), Some(10), "{field}: {session}");
                    }
                }
                assert_eq!(session["spans"], json!([[10, 20], [30, 40]]));
                assert_eq!(session["live"], live);
            }
        }
    }
}

#[test]
fn agent_supplied_paths_cannot_authorize_village_worktree_reads() {
    let feed = provider(
        "one",
        json!({"version":1,"agents":[{
            "id":"remote","title":"Provider worktree","state":"working","attachedTo":"remote",
            "worktree":true,"checkoutRoot":"/provider/never-probe","repoRoot":"/provider/never-probe",
            "file":"provider.rs","observations":[{"atMs":10,"state":"working",
                "worktree":true,"checkoutRoot":"/provider/observation-never-probe"}]
        }]}),
    );
    let mut data = data();
    data["factories"][0]["repoRoot"] = json!("/selected/local");
    AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
    let village = crate::world::village_source_in(&data, Some("verified-repo"), None).unwrap();
    assert_eq!(village.checkout, "/selected/local");
    assert!(
        village.files.is_empty(),
        "provider paths must not become local ActiveFiles"
    );
    for field in ["externalAgents", "externalAgentTimeline"] {
        assert_eq!(data[field][0]["attachedTo"], "remote");
        assert!(data[field][0]["checkoutRoot"].is_null());
        assert!(data[field][0]["observations"][0]["checkoutRoot"].is_null());
    }
}

#[test]
fn agent_observations_keep_the_resolved_session_binding() {
    let view: WorkspaceState = serde_json::from_value(json!({
        "scope":{"id":"authorized","sources":["provider"]},
        "repositories":[
            {"id":{"source":"provider","id":"one"},"label":"One"},
            {"id":{"source":"provider","id":"two"},"label":"Two"}
        ],
        "runs":[{"id":{"source":"provider","id":"run"},"repository":{"source":"provider","id":"one"}}]
    })).unwrap();
    for live in [false, true] {
        for (link, resolved) in [
            (json!({"repository":{"source":"provider","id":"one"}}), true),
            (json!({"run":{"source":"provider","id":"run"}}), true),
            (json!({"repository":{"source":"missing","id":"one"}}), false),
            (
                json!({"repository":{"source":"provider","id":"two"},"run":{"source":"provider","id":"run"}}),
                false,
            ),
        ] {
            let mut data = data();
            crate::world::compatibility::append(&mut data, std::slice::from_ref(&view));
            let expected = data["factories"][2].clone();
            let other = &data["factories"][3];
            let mut row = json!({"id":"same","title":"Scoped session","scope":"authorized",
            "startedMs":10,"endedMs":40,"spans":[[10,40]],"observations":[
                {"atMs":10,"state":"working","attachedTo":other["factory"],"repoId":other["repoId"]},
                {"atMs":20,"state":"idle","attachedTo":"one","repoId":"one"},
                {"atMs":30,"state":"working"}
            ]});
            row.as_object_mut()
                .unwrap()
                .extend(link.as_object().unwrap().clone());
            let mut payload = json!({"version":1});
            payload[if live { "agents" } else { "timeline" }] = json!([row]);
            AgentContributions::load(&AgentFeedSet::none().with_feed(provider("one", payload)))
                .append(&mut data, std::slice::from_ref(&view));
            let session = &data["externalAgentTimeline"][0];
            for sample in std::iter::once(session).chain(items(&session["observations"])) {
                if resolved {
                    assert_eq!(sample["attachedTo"], expected["factory"]);
                    assert_eq!(sample["repoId"], expected["repoId"]);
                } else {
                    assert!(sample.get("attachedTo").is_none());
                    assert!(sample.get("repoId").is_none());
                }
            }
        }
    }
}

#[test]
fn agent_live_starts_reopen_history_without_spans_or_observations() {
    for field in ["startedAt", "started", "startedMs"] {
        for state in [Some("working"), Some("idle"), Some("awaiting_input"), None] {
            let mut live = json!({"id":"same","title":"Resumed"});
            live[field] = if field == "startedMs" {
                json!(30)
            } else {
                json!("1970-01-01T00:00:00.030Z")
            };
            if let Some(state) = state {
                live["state"] = json!(state);
            }
            let feed = provider(
                "one",
                json!({"version":1,
                    "timeline":[{"id":"same","title":"Historical","startedMs":10,
                        "endedMs":20,"spans":[[10,20]],"observations":[{"atMs":10,"state":"working"}]}],
                    "agents":[live]
                }),
            );
            let mut data = data();
            AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
            let session = &data["externalAgentTimeline"][0];
            assert_eq!(items(&data["externalAgents"]).len(), 1);
            assert_eq!(session["startedMs"], 10);
            assert!(session.get("endedMs").is_none());
            assert_eq!(session["spans"], json!([[10, 20]]));
            assert_eq!(
                session["observations"],
                json!([
                    {"atMs":10,"state":"working"},
                    {"atMs":20,"state":"stopped"},
                    {"atMs":30,"state":state.unwrap_or("idle")}
                ]),
                "{field}, {state:?}"
            );
        }
    }
}

#[test]
fn agent_live_starts_record_state_and_preserve_same_time_and_later_observations() {
    for state in ["working", "idle", "awaiting_input"] {
        for observations in [
            json!([]),
            json!([{"atMs":10,"state":"idle"}]),
            json!([{"atMs":40,"state":"idle"}]),
            json!([{"atMs":30,"state":"needs_input"}]),
        ] {
            let feed = provider(
                "one",
                json!({"version":1,"agents":[{"id":"same","title":"Live",
                    "startedMs":30,"state":state,"observations":observations}]}),
            );
            let mut data = data();
            AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
            let actual = items(&data["externalAgentTimeline"][0]["observations"]);
            let mut expected = observations.as_array().unwrap().clone();
            if !expected.iter().any(|o| o["atMs"] == 30) {
                expected.push(json!({"atMs":30,"state":state}));
                expected.sort_by_key(|o| o["atMs"].as_i64());
            }
            assert_eq!(actual, expected, "{state}, {observations}");
        }
    }
}

#[test]
fn agent_live_starts_replace_equal_time_stops() {
    for state in ["working", "idle", "awaiting_input"] {
        let feed = provider(
            "one",
            json!({"version":1,
                "timeline":[{"id":"same","title":"Historical","startedMs":10,
                    "endedMs":20,"observations":[{"atMs":10,"state":"working"}]}],
                "agents":[{"id":"same","title":"Resumed","startedMs":20,"state":state}]
            }),
        );
        let mut data = data();
        AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
        let session = &data["externalAgentTimeline"][0];
        assert_eq!(session["startedMs"], 10);
        assert!(session.get("endedMs").is_none());
        assert_eq!(
            session["observations"],
            json!([{"atMs":10,"state":"working"},{"atMs":20,"state":state}]),
            "{state}"
        );
    }
}

#[test]
fn agent_live_starts_preserve_explicit_observations_at_historical_ends() {
    for start in [20, 30] {
        for spans in [json!([]), json!([[start, 40]])] {
            let observed = json!({"atMs":start,"state":"needs_input",
                "action":"Waiting for a decision","folder":"src"});
            let feed = provider(
                "one",
                json!({"version":1,
                    "timeline":[{"id":"same","title":"Historical","startedMs":10,
                        "endedMs":20,"observations":[{"atMs":10,"state":"working"}]}],
                    "agents":[{"id":"same","title":"Resumed","startedMs":start,
                        "state":"working","spans":spans,"observations":[observed,
                            {"atMs":40,"state":"idle"}]}]
                }),
            );
            let mut data = data();
            AgentContributions::load(&AgentFeedSet::none().with_feed(feed)).append(&mut data, &[]);
            let mut expected = vec![json!({"atMs":10,"state":"working"})];
            if start > 20 {
                expected.push(json!({"atMs":20,"state":"stopped"}));
            }
            expected.extend([observed, json!({"atMs":40,"state":"idle"})]);
            assert_eq!(
                data["externalAgentTimeline"][0]["observations"],
                json!(expected)
            );
            assert_eq!(data["externalAgents"][0]["observations"], json!(expected));
        }
    }
}

#[test]
fn agent_covering_spans_preserve_observations_without_losing_gaps_or_final_bounds() {
    for start in [15, 20, 30] {
        for live in [true, false] {
            let observed = json!({"atMs":20,"state":"needs_input",
                "action":"Waiting","folder":"src"});
            let mut resumed = json!({"id":"same","title":"Resumed","state":"working",
                "spans":[[start,if live {40} else {50}]],
                "observations":[observed,{"atMs":45,"state":"idle"}]});
            let mut payload = json!({"version":1,"timeline":[{"id":"same",
                "title":"Historical","startedMs":10,"endedMs":20,
                "observations":[{"atMs":10,"state":"working"}]}]});
            if live {
                payload["agents"] = json!([resumed]);
            } else {
                resumed["endedMs"] = json!(40);
                payload["timeline"].as_array_mut().unwrap().push(resumed);
            }
            let mut data = data();
            AgentContributions::load(&AgentFeedSet::none().with_feed(provider("one", payload)))
                .append(&mut data, &[]);
            let mut expected = vec![json!({"atMs":10,"state":"working"})];
            if start <= 20 {
                expected.push(observed);
            } else {
                expected.extend([
                    json!({"atMs":20,"state":"stopped"}),
                    json!({"atMs":30,"state":"working"}),
                ]);
            }
            expected.push(if live {
                json!({"atMs":45,"state":"idle"})
            } else {
                json!({"atMs":40,"state":"stopped"})
            });
            let session = &data["externalAgentTimeline"][0];
            assert_eq!(
                session["observations"],
                json!(expected),
                "{start}, live={live}"
            );
            if !live {
                assert_eq!(session["endedMs"], 40);
            }
        }
    }
}
