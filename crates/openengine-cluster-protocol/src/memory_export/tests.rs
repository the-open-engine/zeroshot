use super::*;
use serde_json::json;

pub(crate) fn lesson() -> MemoryExportLesson {
    MemoryExportLesson {
        id: "lesson-7".into(),
        revision: 3,
        scope: MemoryExportScope::Graph,
        repository_id: None,
        repository: None,
        graph_hash: Some("a".repeat(64)),
        node_id: Some("review".into()),
        title: "Verify generated files".into(),
        recommendation: "Run the schema check after editing protocol types.".into(),
        created_at: None,
        updated_at: Some(1797465600000),
    }
}

#[test]
fn request_rejects_unknown_duplicate_null_invalid_and_conflicting_filters() {
    for text in [
        r#"{"repository":null}"#,
        r#"{"scope":null}"#,
        r#"{"graph_hash":null}"#,
        r#"{"repository_id":null}"#,
        r#"{"scope":"graph","scope":"graph"}"#,
        r#"{"workspace":"/tmp"}"#,
        "[]",
        "null",
        r#"{"scope":"all"}"#,
    ] {
        assert!(
            serde_json::from_str::<MemoryExportRequest>(text).is_err(),
            "{text}"
        );
    }
    for request in [
        MemoryExportRequest {
            repository: Some("https://github.com/a/b".into()),
            ..Default::default()
        },
        MemoryExportRequest {
            repository: Some("a/b".into()),
            repository_id: Some("repo:1".into()),
            ..Default::default()
        },
        MemoryExportRequest {
            graph_hash: Some("A".repeat(64)),
            ..Default::default()
        },
        MemoryExportRequest {
            graph_hash: Some("a".repeat(64)),
            scope: Some(MemoryExportScope::Repository),
            ..Default::default()
        },
        MemoryExportRequest {
            repository_id: Some("https://secret@host/a/b".into()),
            ..Default::default()
        },
    ] {
        assert!(request.validate().is_err());
    }
    assert_eq!(
        serde_json::to_string(&MemoryExportRequest::default()).unwrap(),
        "{}"
    );
}

#[test]
fn response_requires_nullable_fields_but_accepts_additions_and_rejects_duplicates() {
    let response = MemoryExportResponse {
        lessons: vec![lesson()],
        ..Default::default()
    };
    response.validate(&Default::default()).unwrap();
    let mut value = serde_json::to_value(&response).unwrap();
    for field in [
        "repository_id",
        "repository",
        "graph_hash",
        "node_id",
        "created_at",
        "updated_at",
    ] {
        let mut missing = value.clone();
        missing["lessons"][0].as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<MemoryExportResponse>(missing).is_err(),
            "{field}"
        );
    }
    value["extra"] = json!({"future":true});
    value["lessons"][0]["extra"] = json!(42);
    serde_json::from_value::<MemoryExportResponse>(value).unwrap();
    for text in [
        r#"{"format_version":1,"lessons":[],"format_version":1}"#,
        r#"{"format_version":1,"lessons":[],"extra":1,"extra":2}"#,
        r#"{"format_version":1,"lessons":[],"extra":{"x":1,"x":2}}"#,
        "[1,[]]",
        r#"{"format_version":1,"lessons":[["lesson-7",3,"graph",null,null,null,null,"title","advice",null,null]]}"#,
    ] {
        assert!(serde_json::from_str::<MemoryExportResponse>(text).is_err());
    }
}

#[test]
fn response_validates_entire_snapshot_without_partial_success() {
    let mut response = MemoryExportResponse {
        lessons: vec![lesson()],
        ..Default::default()
    };
    let request = MemoryExportRequest {
        repository_id: Some("repo:elsewhere".into()),
        ..Default::default()
    };
    assert!(response.validate(&request).is_err());
    response.lessons.push(lesson());
    assert!(response.validate(&Default::default()).is_err());
    response.lessons.pop();
    response.lessons[0].repository = Some("https://secret@github.com/a/b".into());
    assert!(response.validate(&Default::default()).is_err());
    response.lessons[0] = lesson();
    response.lessons[0].revision = 0;
    assert!(response.validate(&Default::default()).is_err());
    response.lessons[0] = lesson();
    response.lessons[0].scope = MemoryExportScope::Repository;
    assert!(response.validate(&Default::default()).is_err());
    response.lessons[0] = lesson();
    response.lessons[0].updated_at = Some(0);
    assert!(response.validate(&Default::default()).is_err());
    response.lessons[0] = lesson();
    response.format_version = 2;
    assert!(response.validate(&Default::default()).is_err());
    response.format_version = 1;
    response.lessons = vec![lesson(); MAX_MEMORY_EXPORT_LESSONS + 1];
    assert_eq!(
        response.validate(&Default::default()),
        Err("unsupported or oversized memory export")
    );
}

#[test]
fn dedicated_limit_fits_maximum_records_including_json_escaping() {
    let mut record = lesson();
    record.id = "i".repeat(96);
    record.repository_id = Some("r".repeat(256));
    record.repository = Some(format!("o/{}", "r".repeat(253)));
    record.node_id = Some("n".repeat(128));
    record.title = "\"\\".repeat(48);
    record.recommendation = "\"\\".repeat(320);
    record.revision = i64::MAX as u64;
    record.created_at = Some(i64::MAX as u64);
    record.updated_at = Some(i64::MAX as u64);
    record.validate().unwrap();
    // Only title/recommendation can escape. Controls are forbidden; UTF-8 is emitted literally.
    // All other strings use ASCII grammars. This record maximizes every field and escaped byte.
    let maximum_record = serde_json::to_vec(&record).unwrap().len();
    assert!(maximum_record < 4096);
    assert!(
        (maximum_record + 1) * MAX_MEMORY_EXPORT_LESSONS + 64 < MAX_MEMORY_EXPORT_RESPONSE_BYTES
    );
}

#[test]
fn malformed_optional_capability_is_isolated() {
    for marker in [
        json!(7),
        json!({"kind":7}),
        json!({"kind":MEMORY_EXPORT_KIND,"path":"https://evil"}),
    ] {
        let extensions: crate::TargetDiscoveryExtensions =
            serde_json::from_value(json!({"memory_export":marker})).unwrap();
        assert!(extensions.memory_export.is_none());
    }
}

#[test]
fn schema_requires_nullable_fields_and_forbids_null_request_filters() {
    let response = serde_json::to_value(schemars::schema_for!(MemoryExportLesson)).unwrap();
    for field in [
        "repository_id",
        "repository",
        "graph_hash",
        "node_id",
        "created_at",
        "updated_at",
    ] {
        assert!(
            response["required"]
                .as_array()
                .unwrap()
                .contains(&json!(field))
        );
        assert!(
            response["properties"][field]["type"]
                .as_array()
                .unwrap()
                .contains(&json!("null"))
        );
    }
    let request = serde_json::to_value(schemars::schema_for!(MemoryExportRequest)).unwrap();
    assert_eq!(request["properties"]["repository"]["type"], "string");
    assert!(request.get("required").is_none());
}
