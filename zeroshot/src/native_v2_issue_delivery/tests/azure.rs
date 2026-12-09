use super::*;
use crate::source_code_provider::adapters::core::{AZURE_DEVOPS_PROVIDER_ID, azure_devops::urls};

fn azure_adapter(project_url: &str) -> IssueDeliveryAdapter {
    let (base_url, project) = urls::project_reference(project_url).unwrap();
    let forge = SourceForgeIdentity {
        provider: SourceForgeProviderId::new(AZURE_DEVOPS_PROVIDER_ID).unwrap(),
        repository: SourceRepositoryId::new(format!("{project}/repo")).unwrap(),
        base_url: Some(base_url),
    };
    IssueDeliveryAdapter {
        lineage: openengine_cluster_protocol::RunId::new("test-run"),
        api: IssueApi::new(&forge, ForgeNetwork::default()).unwrap(),
        forge,
        store: Arc::new(Store::default()),
        serial: Default::default(),
    }
}

#[tokio::test]
async fn azure_issue_destinations_preserve_project_and_organization() {
    let project = "https://dev.azure.com/acme/My%20Project";
    let adapter = azure_adapter(project);
    let submit = async |entry| {
        adapter
            .prepare(&json!({"issues":[entry]}), &binding(), None)
            .await
    };
    let item = format!("{project}/_workitems/edit/19");
    let parsed = crate::issue_tracker::parse_issue_url(&format!("{item}?view=discussion")).unwrap();
    assert_eq!(parsed.key, "My Project#19");
    assert_eq!(parsed.url, item);
    assert!(
        submit(json!({"url":project,"title":"create"}))
            .await
            .is_ok()
    );
    assert!(submit(json!({"url":item,"comments":["ok"]})).await.is_ok());
    for url in [
        item.replace("/acme/", "/other/"),
        item.replace("/My%20Project/", "/Other/"),
        item.replace("/19", "/01"),
        item.replace("%20", "%2F"),
    ] {
        assert!(submit(json!({"url":url,"comments":["no"]})).await.is_err());
    }
    for tag in ["a;b", " a", "a,b", ""] {
        assert!(submit(json!({"url":item,"labels":[tag]})).await.is_err());
    }
}

async fn publish(adapter: &IssueDeliveryAdapter, token: &str, input: Value) -> String {
    let mut call = invocation(adapter, input).await;
    call.environment = ResolvedEnvironment::exact(
        &call.node.binding,
        BTreeMap::from([(
            EnvironmentVariableName::new("AZURE_DEVOPS_TOKEN").unwrap(),
            token.to_owned(),
        )]),
    )
    .unwrap();
    let (_cancel, control, _durable) =
        crate::native_v2_runner::test_support::control_with_capacity(4096);
    let WorkerOutcome::Verifier { output, .. } = adapter.run(call, control).await.unwrap() else {
        panic!("expected issue result")
    };
    output["issues"][0]["url"].as_str().unwrap().to_owned()
}

/// Creates one backlog item in an explicitly supplied disposable Azure DevOps project.
#[tokio::test]
#[ignore = "requires a disposable AZURE_DEVOPS_TEST_PROJECT_URL and AZURE_DEVOPS_TOKEN"]
async fn live_azure_boards_issue_delivery() {
    use crate::source_code_provider::{
        SourceDeliveryCredential, adapters::core::azure_devops::api::ApiRequest,
    };
    use crate::source_code_provider::adapters::issues::azure::work_item;
    let project_url = std::env::var("AZURE_DEVOPS_TEST_PROJECT_URL").unwrap();
    let token = std::env::var("AZURE_DEVOPS_TOKEN").unwrap();
    let adapter = azure_adapter(&project_url);
    let publish = |input| publish(&adapter, &token, input);
    let create = json!({"issues": [{
        "url": project_url,
        "title": "Zeroshot adapter verification",
        "body": "Read the **requirements**.",
        "labels": ["initial", "keep"],
        "comments": ["First comment"]
    }]});
    let url = publish(create.clone()).await;
    assert_eq!(publish(create).await, url);
    let change = json!({"issues": [{
        "url": url, "labels": ["verified"], "removeLabels": ["initial"],
        "comments": ["Second comment"], "close": true
    }]});
    assert_eq!(publish(change.clone()).await, url);
    assert_eq!(publish(change).await, url);
    let dest = classify(&url, &adapter.forge).unwrap();
    let id = dest.issue.unwrap();
    let api = adapter.api.boards.as_ref().unwrap();
    let cred = SourceDeliveryCredential::token(&token);
    let item = work_item(api, &dest.repository, id, cred).await.unwrap();
    let fields = &item["fields"];
    assert_eq!(fields["System.Title"], "Zeroshot adapter verification");
    assert_eq!(fields["System.Description"], "Read the **requirements**.");
    assert_eq!(fields["System.Tags"], "keep; verified");
    assert_completed(api, &dest.repository, fields, cred).await;
    let id_text = id.to_string();
    let comments = [
        &*dest.repository,
        "_apis",
        "wit",
        "workitems",
        &id_text,
        "comments",
    ];
    let notes: Value = api
        .json(ApiRequest::get(&comments).version("7.1-preview.4"), cred)
        .await
        .unwrap();
    let comments = notes["comments"].as_array().unwrap();
    for expected in ["First comment", "Second comment"] {
        assert_eq!(comments.iter().filter(|c| c["text"] == expected).count(), 1);
    }
    if let Ok(other) = std::env::var("AZURE_DEVOPS_TEST_OTHER_PROJECT") {
        let foreign = urls::web_url(
            api.organization(),
            &[&other, "_workitems", "edit", &id_text],
        )
        .unwrap();
        let batch = json!({"issues":[{"url":url,"comments":["Must not send"]},{"url":foreign.as_str(),"close":true}]});
        assert!(
            adapter
                .prepare(&batch, &binding(), Some(&token))
                .await
                .is_err()
        );
        assert!(matches!(
            work_item(api, &other, id, cred).await,
            Err(crate::source_code_provider::SourceDeliveryError::Identity(
                _
            ))
        ));
    }
    let clear = json!({"issues":[{"url":url,"removeLabels":["keep","verified"]}]});
    assert_eq!(publish(clear).await, url);
    assert!(
        work_item(api, &dest.repository, id, cred).await.unwrap()["fields"]["System.Tags"]
            .is_null()
    );
    let guid_url = item["_links"]["html"]["href"].as_str().unwrap();
    let first_tag = json!({"issues":[{"url":guid_url,"labels":["first"]}]});
    assert_eq!(publish(first_tag).await, url);
    assert_eq!(
        work_item(api, &dest.repository, id, cred).await.unwrap()["fields"]["System.Tags"],
        "first"
    );
    println!("Verified {url}, including its GUID alias {guid_url}");
}

async fn assert_completed(
    api: &crate::source_code_provider::adapters::core::azure_devops::api::Api,
    project: &str,
    fields: &Value,
    cred: crate::source_code_provider::SourceDeliveryCredential<'_>,
) {
    use crate::source_code_provider::adapters::core::azure_devops::api::ApiRequest;
    let kind = fields["System.WorkItemType"].as_str().unwrap();
    let states = [project, "_apis", "wit", "workitemtypes", kind, "states"];
    let states: Value = api.json(ApiRequest::get(&states), cred).await.unwrap();
    assert!(
        states["value"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["category"] == "Completed" && s["name"] == fields["System.State"])
    );
}

/// The PR and work item caller supplies must both belong to a disposable project.
#[tokio::test]
#[ignore = "requires AZURE_DEVOPS_TEST_WORK_ITEM_URL, AZURE_DEVOPS_TEST_PR_ID and AZURE_DEVOPS_TOKEN"]
async fn live_azure_boards_association() {
    use crate::source_code_provider::{
        DeliveryTarget, SourceReviewRequest, SourceDeliveryCredential,
        adapters::{core::azure_devops::api::ApiRequest, issues::azure::link_pull_request},
    };
    let link = std::env::var("AZURE_DEVOPS_TEST_WORK_ITEM_URL").unwrap();
    let pr_id = std::env::var("AZURE_DEVOPS_TEST_PR_ID").unwrap();
    let token = std::env::var("AZURE_DEVOPS_TOKEN").unwrap();
    let cred = SourceDeliveryCredential::token(&token);
    let work = urls::discussion(&link).unwrap();
    let base = SourceForgeBaseUrl::new(work.base_url.unwrap()).unwrap();
    let api = crate::source_code_provider::adapters::core::azure_devops::api::Api::new(
        &base,
        ForgeNetwork::default(),
    )
    .unwrap();
    let project = &work.repository;
    let pr: Value = api
        .json(
            ApiRequest::get(&[project, "_apis", "git", "pullrequests", &pr_id]),
            cred,
        )
        .await
        .unwrap();
    let repo = pr["repository"]["name"].as_str().unwrap();
    let artifact = pr["artifactId"].as_str().unwrap();
    let target = DeliveryTarget::new(format!("{project}/{repo}"), "main", "a".repeat(40)).unwrap();
    let review = SourceReviewRequest {
        known_review: None,
        include_terminal_reviews: false,
        target,
        head_branch: String::new(),
        head_revision: String::new(),
        title: String::new(),
        description: String::new(),
        source_issue: None,
        issue_link: Some(format!("Issue: {link}")),
    };
    for _ in 0..2 {
        link_pull_request(
            &api,
            &review,
            (
                pr["repository"]["project"]["name"].as_str().unwrap(),
                artifact,
            ),
            cred,
        )
        .await
        .unwrap();
    }
    let items: Value = api
        .json(
            ApiRequest::get(&[
                project,
                "_apis",
                "git",
                "repositories",
                repo,
                "pullrequests",
                &pr_id,
                "workitems",
            ]),
            cred,
        )
        .await
        .unwrap();
    assert_eq!(
        items["value"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["id"] == work.discussion_id)
            .count(),
        1
    );
    println!("Verified PR {pr_id} association with {link}");
}
