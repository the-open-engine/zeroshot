use super::*;

#[tokio::test]
#[ignore = "requires an existing AZURE_DEVOPS_TEST_WORK_ITEM_URL and az login"]
async fn live_azure_board_task_from() {
    let url = std::env::var("AZURE_DEVOPS_TEST_WORK_ITEM_URL").unwrap();
    let issue = crate::issue_tracker::parse_issue_url(&url).unwrap();
    let reader = IssueReader::new(&issue, None, &|key| std::env::var_os(key))
        .await
        .unwrap();
    let task = reader.read().await.unwrap();
    assert_eq!(task.url, url);
    assert!(task.text.contains("quoted from the tracker"));
    assert!(task.text.contains(&issue.key));
    println!("Verified --task-from {url}");
}
