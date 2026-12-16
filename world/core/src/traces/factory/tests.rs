use super::*;

fn timeline(entry: Value) -> Value {
    let entry = serde_json::from_value(entry).unwrap();
    let cfg = FactoryBinding {
        title_prefix: "Auto:".into(),
        ..Default::default()
    };
    let run = json!({"runId": "repair-run", "title": "Auto: Repair dependency"});
    let traces = Map::from_iter([(
        "repair-run".into(),
        json!({"started": "2025-01-01T00:00:00Z", "outcome": "succeeded"}),
    )]);
    serde_json::to_value(runs(&entry, &cfg, &[run], &traces, 0)).unwrap()
}

#[test]
fn live_job_metadata_uses_nonempty_titles_and_categories() {
    for (job, title, category) in [
        (
            json!({"title": "", "category": "", "kind": "repair"}),
            "Auto: Repair dependency",
            json!("repair"),
        ),
        (
            json!({"kind": "repair"}),
            "Auto: Repair dependency",
            json!("repair"),
        ),
        (
            json!({"title": "", "category": "", "kind": ""}),
            "Auto: Repair dependency",
            Value::Null,
        ),
        (
            json!({"title": "Pinned job", "category": "feature", "kind": "repair"}),
            "Pinned job",
            json!("feature"),
        ),
    ] {
        let rows = timeline(json!({"lanes": [{"lane": "A", "run": "repair-run", "job": job}]}));
        assert_eq!(rows[0]["jobTitle"], title, "job: {job}");
        assert_eq!(rows[0]["category"], category, "job: {job}");
    }
}

#[test]
fn ledger_titles_fall_back_only_when_empty_or_absent() {
    for (metadata, title) in [
        (json!({"title": ""}), "Auto: Repair dependency"),
        (json!({}), "Auto: Repair dependency"),
        (json!({"title": "Ledger job"}), "Ledger job"),
    ] {
        let mut row = metadata;
        row["runId"] = json!("repair-run");
        row["category"] = json!("repair");
        let rows = timeline(json!({"ledgerTimeline": [row]}));
        assert_eq!(rows[0]["jobTitle"], title);
        assert_eq!(rows[0]["category"], "repair");
    }
}
