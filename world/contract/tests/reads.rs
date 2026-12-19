#![allow(clippy::unwrap_used)] // Synthetic wire fixtures.
use zeroshot_world_contract::{*, model::*};

#[test]
fn checkpoint_and_successive_changes_equal_independent_full_read() {
    let (before, deltas, after) = example::sequence();
    let mut cache = ViewCache::new(before.position.view.clone());
    // Exercise the actual wire boundary, not just in-memory structs.
    let wire = |read: WorldRead| {
        serde_json::from_slice::<WorldRead>(&serde_json::to_vec(&read).unwrap()).unwrap()
    };
    let WorldRead::Checkpoint(before) = wire(WorldRead::Checkpoint(before)) else {
        panic!()
    };
    cache.checkpoint(before).unwrap();
    for change in deltas {
        let WorldRead::Changes(change) = wire(WorldRead::Changes(change)) else {
            panic!()
        };
        cache.apply(change).unwrap();
    }
    assert_eq!(cache.get(), Some(&after));
}

#[test]
fn stale_duplicate_skipped_and_foreign_changes_require_checkpoint() {
    let (before, deltas, after) = example::sequence();
    for bad in [deltas[0].clone(), deltas[1].clone()] {
        let mut cache = ViewCache::new(before.position.view.clone());
        cache.checkpoint(before.clone()).unwrap();
        if bad.base_revision == 10 {
            cache.apply(bad.clone()).unwrap();
        } // duplicate
        assert_eq!(cache.apply(bad), Err(ReadError::CheckpointRequired));
        assert!(cache.get().is_none());
        cache.checkpoint(after.clone()).unwrap();
        assert_eq!(
            cache.apply(deltas[0].clone()),
            Err(ReadError::CheckpointRequired)
        ); // stale
        assert!(cache.get().is_none());
    }
    for field in ["viewer", "organization", "grants"] {
        let mut view = before.position.view.clone();
        view.id = format!("new-{field}");
        let mut cache = ViewCache::new(before.position.view.clone());
        cache.checkpoint(before.clone()).unwrap();
        cache.change_view(view.clone());
        assert!(cache.get().is_none());
        assert_eq!(
            cache.apply(deltas[0].clone()),
            Err(ReadError::CheckpointRequired)
        );
        assert_eq!(
            cache.checkpoint(before.clone()),
            Err(ReadError::CheckpointRequired)
        );
        let mut fresh = before.clone();
        fresh.position.view = view;
        cache.checkpoint(fresh).unwrap();
    }
}

#[test]
fn conflicting_edits_and_graph_mutation_fail_atomically() {
    let (before, mut deltas, _) = example::sequence();
    let mut cache = ViewCache::new(before.position.view.clone());
    cache.checkpoint(before.clone()).unwrap();
    deltas[0]
        .changes
        .repositories
        .remove
        .push(before.state.repositories[0].id.clone());
    assert_eq!(cache.apply(deltas[0].clone()), Err(ReadError::Invalid));
    assert!(cache.get().is_none());
    let (_, mut deltas, _) = example::sequence();
    cache.checkpoint(before.clone()).unwrap();
    let mut graph = before.state.graphs[0].clone();
    graph.version = "changed".into();
    deltas[0].changes.graphs.upsert.push(graph);
    assert_eq!(cache.apply(deltas[0].clone()), Err(ReadError::Invalid));
    assert!(cache.get().is_none());
}

#[test]
fn pages_bind_view_revision_resource_and_run() {
    let (_, _, checkpoint) = example::sequence();
    let resource = DetailResource::ExecutionHistory(checkpoint.state.runs[1].id.clone());
    let cursor = ReadCursor {
        position: checkpoint.position.clone(),
        resource: resource.clone(),
        token: "opaque-page-2".into(),
    };
    cursor.validate(&checkpoint.position, &resource).unwrap();
    let mut stale = checkpoint.position.clone();
    stale.revision -= 1;
    assert!(cursor.validate(&stale, &resource).is_err());
    stale.view.id = "another-view".into();
    assert!(cursor.validate(&stale, &resource).is_err());
    assert!(
        cursor
            .validate(
                &checkpoint.position,
                &DetailResource::Repository(checkpoint.state.repositories[0].id.clone())
            )
            .is_err()
    );
    assert!(
        cursor
            .validate(
                &checkpoint.position,
                &DetailResource::ExecutionHistory(checkpoint.state.runs[0].id.clone())
            )
            .is_err()
    );
}

#[test]
fn projection_preserves_authorized_session_activity_timestamps() {
    let (checkpoint, _, _) = example::sequence();
    let mut state = checkpoint.state;
    let session = &mut state.sessions[0];
    session.started = Some("2025-01-01T12:00:00Z".into());
    session.last_active = Some("2025-01-01T12:04:00Z".into());
    session.ended = Some("2025-01-01T12:05:00Z".into());
    let projected = project_authorized(&state, state.scope.clone(), |_, _| true);
    assert_eq!(projected.sessions[0].started, state.sessions[0].started);
    assert_eq!(
        projected.sessions[0].last_active,
        state.sessions[0].last_active
    );
    assert_eq!(projected.sessions[0].ended, state.sessions[0].ended);
    let wire = serde_json::to_value(projected).unwrap();
    assert_eq!(wire["sessions"][0]["lastActive"], "2025-01-01T12:04:00Z");
}

#[test]
fn projection_removes_private_data_and_unauthorized_rows_before_serialization() {
    let (checkpoint, _, _) = example::sequence();
    let mut state = checkpoint.state;
    let secret = "SENTINEL_CREDENTIAL";
    state
        .extra
        .insert("future".into(), serde_json::json!({"nested": secret}));
    state.repositories[0].repo_root = Some("/SENTINEL_PRIVATE_PATH".into());
    state.repositories[0].web_url = Some("https://SENTINEL_CREDENTIAL@example.invalid/".into());
    state.runs[0].checkout_root = Some(Some("/SENTINEL_PRIVATE_PATH".into()));
    state.sessions[0].title = Some("SENTINEL_TRANSCRIPT".into());
    state.sessions[0].action = Some("SENTINEL_TRANSCRIPT".into());
    state.sessions[0].file = Some("/SENTINEL_PRIVATE_PATH".into());
    state.artifacts[0].path = Some("/SENTINEL_PRIVATE_PATH".into());
    state.artifacts[0]
        .extra
        .insert("credentials".into(), serde_json::json!(secret));
    let mut other = state.runs[0].clone();
    other.id.id = "SENTINEL_OTHER_USER".into();
    state.runs[0].parent = Some(other.id.clone());
    state.runs.push(other);
    let projected = project_authorized(&state, state.scope.clone(), |_, id| {
        id.id != "SENTINEL_OTHER_USER"
    });
    assert_eq!(projected.sessions.len(), 1);
    let wire = serde_json::to_string(&projected).unwrap();
    assert!(!wire.contains("SENTINEL"), "{wire}");
    let no_sessions = project_authorized(&state, state.scope.clone(), |kind, id| {
        kind != EntityKind::Session && id.id != "SENTINEL_OTHER_USER"
    });
    assert!(no_sessions.sessions.is_empty());
    assert!(no_sessions.artifacts[0].session.is_none());
}

#[test]
fn complete_checkpoints_and_extension_removal_are_explicit() {
    let (mut before, mut deltas, mut after) = example::sequence();
    before.state.extension_observations = Some(vec![WorkspaceExtensions::default()]);
    before
        .state
        .extra
        .insert("future".into(), serde_json::json!(true));
    deltas[1].changes.extension_observations = Some(None);
    deltas[1].changes.extensions = Some(Default::default());
    after.state.extension_observations = None;
    let mut cache = ViewCache::new(before.position.view.clone());
    cache.checkpoint(before.clone()).unwrap();
    for delta in deltas {
        let delta = serde_json::from_str(&serde_json::to_string(&delta).unwrap()).unwrap();
        cache.apply(delta).unwrap();
    }
    assert_eq!(cache.get(), Some(&after));
    let mut wire = serde_json::to_value(WorldRead::Checkpoint(before)).unwrap();
    wire["data"]["state"]
        .as_object_mut()
        .unwrap()
        .remove("sessions");
    assert!(serde_json::from_value::<WorldRead>(wire).is_err());
}

#[test]
fn replacement_changes_reject_null_and_preserve_omission() {
    let (mut before, _, _) = example::sequence();
    before.state.aliases.push(VerifiedAlias {
        kind: EntityKind::Repository,
        alias: EntityId {
            id: "repo-alias".into(),
            ..before.state.repositories[0].id.clone()
        },
        canonical: before.state.repositories[0].id.clone(),
        ..Default::default()
    });
    before
        .state
        .extra
        .insert("future".into(), serde_json::json!(true));
    let change = Changes {
        position: ViewPosition {
            revision: 11,
            ..before.position.clone()
        },
        base_revision: 10,
        coverage: before.coverage.clone(),
        capabilities: before.capabilities.clone(),
        changes: WorkspaceChanges::default(),
    };
    let wire = serde_json::to_value(WorldRead::Changes(change)).unwrap();
    for field in [
        "eligibility",
        "repositoryRelations",
        "aliases",
        "extensions",
    ] {
        for invalid in [
            serde_json::Value::Null,
            serde_json::json!("not-a-collection"),
        ] {
            let mut invalid_wire = wire.clone();
            invalid_wire["data"]["changes"][field] = invalid.clone();
            assert!(
                serde_json::from_value::<WorldRead>(invalid_wire).is_err(),
                "{field}: {invalid}"
            );
        }
        for replacement in [
            None,
            Some(if field == "extensions" {
                serde_json::json!({})
            } else {
                serde_json::json!([])
            }),
        ] {
            let mut wire = wire.clone();
            if let Some(value) = &replacement {
                wire["data"]["changes"][field] = value.clone();
            }
            let WorldRead::Changes(change) = serde_json::from_value::<WorldRead>(wire).unwrap()
            else {
                panic!()
            };
            let mut cache = ViewCache::new(before.position.view.clone());
            cache.checkpoint(before.clone()).unwrap();
            cache.apply(change).unwrap();
            let mut expected = before.clone();
            expected.position.revision = 11;
            if replacement.is_some() {
                match field {
                    "eligibility" => expected.state.eligibility.clear(),
                    "repositoryRelations" => expected.state.repository_relations.clear(),
                    "aliases" => expected.state.aliases.clear(),
                    "extensions" => expected.state.extra.clear(),
                    _ => unreachable!(),
                }
            }
            assert_eq!(cache.get(), Some(&expected), "{field}: {replacement:?}");
        }
    }
}

#[test]
fn detail_pages_match_entity_keys_independently_of_additive_metadata() {
    let (mut before, _, _) = example::sequence();
    let decorate = |id: &EntityId, value: &str| {
        let mut id = id.clone();
        id.extra.insert("display".into(), serde_json::json!(value));
        id
    };
    let run = before.state.runs[0].id.clone();
    let repository = before.state.repositories[0].id.clone();
    before.state.runs[0].id = decorate(&run, "checkpoint");
    before.state.repositories[0].id = decorate(&repository, "checkpoint");
    let mut cache = ViewCache::new(before.position.view.clone());
    cache.checkpoint(before.clone()).unwrap();
    for (selected, returned) in [("", "page"), ("selected", ""), ("selected", "page")] {
        let with_metadata = |id: &EntityId, value: &str| {
            if value.is_empty() {
                id.clone()
            } else {
                decorate(id, value)
            }
        };
        let selected_run = with_metadata(&run, selected);
        let selected_repository = with_metadata(&repository, selected);
        let mut history = ExecutionHistory {
            position: before.position.clone(),
            run: with_metadata(&run, returned),
            coverage: Coverage::Partial,
            executions: before.state.executions.clone(),
            next: Some(ReadCursor {
                position: before.position.clone(),
                resource: DetailResource::ExecutionHistory(decorate(&run, "cursor")),
                token: "page-2".into(),
            }),
        };
        history.executions[0].run = decorate(&run, "row");
        let detail = RepositoryDetail {
            position: before.position.clone(),
            repository: with_metadata(&repository, returned),
            coverage: Coverage::Partial,
            files: vec![],
            next: Some(ReadCursor {
                position: before.position.clone(),
                resource: DetailResource::Repository(decorate(&repository, "cursor")),
                token: "page-2".into(),
            }),
        };
        history.validate(&before.position, &selected_run).unwrap();
        detail
            .validate(&before.position, &selected_repository)
            .unwrap();
        for change_source in [false, true] {
            let foreign = |id: &EntityId| {
                let mut id = id.clone();
                if change_source {
                    id.source = "another-source".into();
                } else {
                    id.id = "another-id".into();
                }
                id
            };
            assert_eq!(
                history.validate(&before.position, &foreign(&selected_run)),
                Err(ReadError::CheckpointRequired)
            );
            assert_eq!(
                detail.validate(&before.position, &foreign(&selected_repository)),
                Err(ReadError::CheckpointRequired)
            );
            let mut invalid_history = history.clone();
            invalid_history.executions[0].run = foreign(&run);
            assert_eq!(
                invalid_history.validate(&before.position, &selected_run),
                Err(ReadError::Invalid)
            );
            for (cursor, matching, wrong_kind) in [
                (
                    history.next.as_ref().unwrap(),
                    DetailResource::ExecutionHistory(foreign(&run)),
                    DetailResource::Repository(run.clone()),
                ),
                (
                    detail.next.as_ref().unwrap(),
                    DetailResource::Repository(foreign(&repository)),
                    DetailResource::ExecutionHistory(repository.clone()),
                ),
            ] {
                assert_eq!(
                    cursor.validate(&before.position, &matching),
                    Err(ReadError::CheckpointRequired)
                );
                assert_eq!(
                    cursor.validate(&before.position, &wrong_kind),
                    Err(ReadError::CheckpointRequired)
                );
            }
        }
    }
}

#[test]
fn detail_responses_validate_the_selected_resource_and_continuation() {
    let (before, _, _) = example::sequence();
    let run = before.state.runs[0].id.clone();
    let mut history = ExecutionHistory {
        position: before.position.clone(),
        run: run.clone(),
        coverage: Coverage::Partial,
        executions: before.state.executions.clone(),
        next: Some(ReadCursor {
            position: before.position.clone(),
            resource: DetailResource::ExecutionHistory(run.clone()),
            token: "page-2".into(),
        }),
    };
    history.validate(&before.position, &run).unwrap();
    history.executions[0].run.id = "another-run".into();
    assert_eq!(
        history.validate(&before.position, &run),
        Err(ReadError::Invalid)
    );
    history.executions.clear();
    history.next.as_mut().unwrap().position.revision += 1;
    assert_eq!(
        history.validate(&before.position, &run),
        Err(ReadError::CheckpointRequired)
    );
    let repo = before.state.repositories[0].id.clone();
    let mut detail = RepositoryDetail {
        position: before.position.clone(),
        repository: repo.clone(),
        coverage: Coverage::Complete,
        files: vec![RepositoryFile {
            path: "src/lib.rs".into(),
            lines: 42,
        }],
        next: None,
    };
    detail.validate(&before.position, &repo).unwrap();
    for path in ["/private/path", "../escape", "C:\\private\\path"] {
        detail.files[0].path = path.into();
        assert_eq!(
            detail.validate(&before.position, &repo),
            Err(ReadError::Invalid)
        );
    }
}

#[test]
fn every_entity_collection_supports_explicit_removal() {
    let (before, _, _) = example::sequence();
    let mut changes = WorkspaceChanges {
        eligibility: Some(vec![]),
        repository_relations: Some(vec![]),
        aliases: Some(vec![]),
        ..Default::default()
    };
    macro_rules! remove { ($($field:ident),*) => {$( changes.$field.remove = before.state.$field.iter().map(|row| row.id.clone()).collect(); )*}; }
    remove!(
        repositories,
        factories,
        graphs,
        runs,
        executions,
        sessions,
        artifacts,
        work
    );
    let delta = Changes {
        position: ViewPosition {
            revision: 11,
            ..before.position.clone()
        },
        base_revision: 10,
        coverage: before.coverage.clone(),
        capabilities: before.capabilities.clone(),
        changes,
    };
    let expected = WorkspaceState {
        scope: before.state.scope.clone(),
        ..Default::default()
    };
    let mut cache = ViewCache::new(before.position.view.clone());
    cache.checkpoint(before).unwrap();
    cache.apply(delta).unwrap();
    assert_eq!(cache.get().unwrap().state, expected);
}
