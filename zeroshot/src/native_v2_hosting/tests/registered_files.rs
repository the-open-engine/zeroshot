use super::*;
use crate::native_v2_files::registered::RunnerFiles;
use openengine_cluster_protocol::{PayloadType, RunWorkspace, WorkspacePlacement};

#[test]
fn registered_file_admission_requires_the_correct_capability_and_scope() {
    let mut request = target_request(submission(
        runtime(BTreeSet::new()),
        &"a".repeat(40),
        "runner-files",
    ));
    let native = RunnerFiles::new(&Default::default(), false);
    let empty_only = RunnerFiles {
        inputs: false,
        library: false,
        ..native
    };
    let contained = RunnerFiles::new(&Default::default(), true);
    request.submission.source = None;
    request.submission.workspace = Some(RunWorkspace {
        placement: WorkspacePlacement::Managed,
        seeds: Vec::new(),
        local_directory: None,
        copy_root: false,
    });
    empty_only.validate(&request).assert_value();
    assert!(contained.validate(&request).is_err());

    let selection = |scope: &str, path: &str| json!({"address":{"scope":{"kind":scope},"path":path},"member":""});
    let local = selection("org", "tool");
    let stage = selection(
        "org",
        &format!(".zeroshot-staging/{}/0/tool", request.run_id.as_str()),
    );
    let sibling = selection(
        "org",
        &format!(".zeroshot-staging/{}/0/tool", uuid::Uuid::now_v7()),
    );
    let only_owned = RunnerFiles {
        inputs: false,
        ..native
    };
    let only_staged = RunnerFiles {
        library: false,
        ..native
    };
    for (value, owned, staged) in [
        (local, true, false),
        (stage, false, true),
        (sibling, false, false),
        (selection("user", "tool"), false, false),
        (
            selection("org", ".zeroshot-staging/malformed"),
            false,
            false,
        ),
    ] {
        request.submission.workspace.as_mut().assert_value().seeds =
            vec![serde_json::from_value(value.clone()).assert_value()];
        assert_eq!(only_owned.validate(&request).is_ok(), owned);
        assert_eq!(only_staged.validate(&request).is_ok(), staged);
        request
            .submission
            .workspace
            .as_mut()
            .assert_value()
            .seeds
            .clear();
        request.submission.graph.initial_input = PayloadType::Filepath;
        request.submission.initial_input = json!({"kind":"target","selection":value});
        assert_eq!(only_owned.validate(&request).is_ok(), owned);
        assert_eq!(only_staged.validate(&request).is_ok(), staged);
        request.submission.graph.initial_input = PayloadType::Null;
        request.submission.initial_input = Value::Null;
    }
    request.submission.graph.initial_input = PayloadType::Filepath;
    for value in [
        json!("/host/path"),
        json!({"kind":"staged","runId":request.run_id,"operation":"private"}),
    ] {
        request.submission.initial_input = value;
        assert!(native.validate(&request).is_err());
    }
}
