use super::{tests::*, *};

#[test]
fn verified_identity_does_not_choose_between_conflicting_relationship_observations() {
    let mut view = fixture();
    let mut observation = view.runs[0].clone();
    observation.id = id("other", "alias-run");
    observation.repository = Some(id("native", "repo-1"));
    observation.factory = Some(id("native", "second-factory"));
    view.runs.push(observation);
    view.aliases.push(VerifiedAlias {
        kind: EntityKind::Run,
        alias: id("other", "alias-run"),
        canonical: id("native", "same-run"),
        ..Default::default()
    });
    let mut reversed = view.clone();
    reversed.runs.reverse();
    for view in [view, reversed] {
        assert!(
            view.resolve(EntityKind::Run, &id("other", "alias-run"))
                .is_some()
        );
        let links = view.links();
        assert!(
            !links
                .iter()
                .any(|l| matches!(l.kind, "runRepository" | "runFactory")
                    && l.from == id("native", "same-run"))
        );
        assert!(
            links
                .iter()
                .any(|l| l.kind == "runRepository" && l.from.id == "adhoc")
        );
        let data = projection(&view);
        assert_eq!(data["expeditionTimeline"].as_array().unwrap().len(), 3);
        let managed = data["expeditionTimeline"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["title"] == "Managed")
            .unwrap();
        assert!(managed.get("attachedTo").is_none());
        assert_visible_endpoints(&view);
    }
}

#[test]
fn artifacts_do_not_link_contradictory_run_execution_or_session_parents() {
    let mut view = fixture();
    view.executions[1].run = id("native", "adhoc");
    view.sessions[1].run = Some(id("native", "adhoc"));
    let links = view.links();
    assert!(
        !links
            .iter()
            .any(|l| matches!(l.kind, "artifactExecution" | "artifactSession"))
    );
    assert!(links.iter().any(|l| l.kind == "artifactRun"));
    assert!(links.iter().any(|l| l.kind == "artifactRepository"));
    assert_visible_endpoints(&view);
}
