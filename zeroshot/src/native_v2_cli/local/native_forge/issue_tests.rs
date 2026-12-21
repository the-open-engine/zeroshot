use super::*;

#[tokio::test]
#[ignore = "requires an existing AZURE_DEVOPS_TEST_WORK_ITEM_URL and az login"]
async fn live_azure_board_task_from() {
    let url = std::env::var("AZURE_DEVOPS_TEST_WORK_ITEM_URL").unwrap();
    let issue = crate::issue_tracker::parse_issue_url(&url).unwrap();
    let reader = ResourceReader::new(&url, None, &|key| std::env::var_os(key))
        .await
        .unwrap();
    let request = ResourceRequest {
        submission_key: None,
        url: url.clone(),
        input: crate::native_v2_cli::BuiltinGraphTemplate::SoftwareChange
            .materialize(crate::native_v2_cli::TemplateDelivery::None)
            .unwrap()
            .initial_input,
        branch: None,
        revision: None,
        connection: None,
    };
    let task = reader
        .read(&request)
        .await
        .unwrap()
        .project(&request.input)
        .unwrap();
    let text = task.initial_input["task"].as_str().unwrap();
    assert_eq!(task.url, url);
    assert!(text.contains("quoted from the tracker"));
    assert!(text.contains(&issue.key));
    println!("Verified --task-from {url}");
}
