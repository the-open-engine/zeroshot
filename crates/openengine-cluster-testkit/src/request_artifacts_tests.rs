use super::*;

#[test]
fn generated_named_detail_and_answer_event_share_the_same_v5_receipt() {
    let examples = artifacts();
    let read = |name: &str| -> Value {
        let example = examples
            .iter()
            .find(|artifact| artifact.relative_path.ends_with(name))
            .expect("generated request example");
        serde_json::from_slice(&example.bytes).expect("generated JSON")
    };
    let detail = read("/answered-request.json");
    let selected = &detail["request"]["values"];
    assert_eq!(selected["issues"].as_array().unwrap().len(), 2);
    assert_eq!(
        read("/suspended-request.json")["request"]["values"],
        *selected
    );
    assert_eq!(
        read("/inbox-show-with-files.json")["request"]["values"],
        *selected
    );
    assert_eq!(read("/request-vector.json")["values"], *selected);
    let event = read("/answer-vector.json");
    for field in ["runId", "answer", "answeredBy", "answeredAt"] {
        assert_eq!(detail[field], event[field], "receipt field {field}");
    }
    for (mut value, vector) in [(detail.clone(), false), (event.clone(), true)] {
        let validate = |value| {
            if vector {
                serde_json::from_value::<RunVector>(value)
                    .unwrap()
                    .content
                    .validate_receipt()
            } else {
                serde_json::from_value::<InboxShowResult>(value)
                    .unwrap()
                    .validate_receipt()
            }
        };
        let original = value["answeredBy"].take();
        for kind in ["run", "future"] {
            value["answeredBy"] = json!({"kind":kind,"id":"supervisor","displayName":"Review"});
            validate(value.clone()).expect("extensible identity");
            let actor: openengine_cluster_protocol::AnsweredBy =
                serde_json::from_value(value["answeredBy"].clone()).unwrap();
            assert_eq!(serde_json::to_value(actor).unwrap(), value["answeredBy"]);
            value["answeredBy"].as_object_mut().unwrap().remove("id");
            assert_eq!(validate(value.clone()).is_err(), kind == "run");
        }
        value["answeredBy"] = original;
        value.as_object_mut().unwrap().remove("answer");
        assert!(
            validate(value.clone()).is_err(),
            "missing new-v5 values are invalid"
        );
        value["answerUnavailable"] = json!(true);
        assert!(
            validate(value.clone()).is_err(),
            "known v5 winners cannot lose their values"
        );
        value["answeredBy"] = json!({"kind":"unknown","displayName":"Answerer unknown"});
        value.as_object_mut().unwrap().remove("answeredAt");
        assert!(
            validate(value.clone()).is_ok(),
            "explicit legacy unavailability"
        );
        value["answer"] = json!({"signals":{},"output":"/private/hydrated/path"});
        assert!(
            validate(value).is_err(),
            "unavailable values cannot contain hydrated JSON"
        );
    }
    assert_eq!(detail["request"]["id"], event["requestId"]);
    serde_json::from_value::<InboxShowResult>(detail)
        .expect("v5 detail")
        .validate_receipt()
        .expect("winning detail");
    serde_json::from_value::<RunVector>(event)
        .expect("v5 vector")
        .content
        .validate_receipt()
        .expect("winning event");
    assert_eq!(
        read("/request-resume.json")["from"]["requestId"],
        "request-1"
    );
    assert_eq!(
        read("/inbox-page.json")["requests"][0]["requestId"],
        "request-1"
    );
}
