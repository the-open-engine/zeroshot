use super::*;
use serde_json::json;

#[test]
fn named_author_requires_matching_effective_grant() {
    let mut acl = json!({
        "token": "repoV2/project/repo",
        "acesDictionary": {"member": {
            "descriptor": "member", "allow": 4, "extendedInfo": {"effectiveAllow": 4}
        }}
    });
    let allowed = |v: &Value| grants(std::slice::from_ref(v), "repoV2/project/repo", "member");
    assert!(allowed(&acl));
    acl["acesDictionary"]["member"]["extendedInfo"]["effectiveDeny"] = json!(4);
    assert!(!allowed(&acl));
    acl["acesDictionary"]["member"]["extendedInfo"] = json!({});
    assert!(!allowed(&acl));
    acl["acesDictionary"]["member"]["extendedInfo"] =
        json!({"effectiveAllow":4,"effectiveDeny":"unknown"});
    assert!(!allowed(&acl));
}
#[test]
fn private_repos_require_active_git_licensed_subject() {
    let ident = Identity {
        id: "id".into(),
        descriptor: "legacy".into(),
        subject_descriptor: Some("subject".into()),
        is_active: true,
        is_container: false,
    };
    let mut grant = json!({
        "id": "id",
        "user": {"subjectKind": "user", "descriptor": "subject"},
        "accessLevel": {"licensingSource": "account", "accountLicenseType": "express", "status": "active"}
    });
    assert!(licensed(&grant, &ident, false));
    grant["accessLevel"]["accountLicenseType"] = json!("stakeholder");
    assert!(!licensed(&grant, &ident, false));
    assert!(licensed(&grant, &ident, true));
    grant["accessLevel"] =
        json!({"licensingSource":"msdn","msdnLicenseType":"enterprise","status":"active"});
    assert!(licensed(&grant, &ident, false));
    grant["user"]["descriptor"] = json!("other");
    assert!(!licensed(&grant, &ident, false));
}
#[tokio::test]
#[ignore = "reads effective permissions of existing Azure organization members"]
async fn azure_live_named_author_permissions() {
    use super::super::{AzureDevOpsAuthority, ForgeNetwork, urls};
    let env = |k| std::env::var(k).unwrap();
    let d = urls::discussion(&env("AZURE_TEST_PR")).unwrap();
    let base = openengine_cluster_protocol::SourceForgeBaseUrl::new(d.base_url.unwrap()).unwrap();
    let a = AzureDevOpsAuthority::new(base, None, ForgeNetwork::default()).unwrap();
    let token = env("AZURE_DEVOPS_TOKEN");
    let cred = SourceDeliveryCredential::token(&token);
    let repo = a.repository(&d.repository, cred).await.unwrap();
    let actor = a.authenticated_user(cred).await.unwrap();
    assert!(caller_contribute(&a.api, &repo, cred).await.unwrap());
    for (ids, allowed) in [
        (env("AZURE_TEST_ALLOWED_AUTHORS"), true),
        (env("AZURE_TEST_DENIED_AUTHORS"), false),
    ] {
        for id in ids.split(',') {
            assert_eq!(
                can_contribute(&a.api, &repo, (id, &actor), cred)
                    .await
                    .unwrap(),
                allowed
            );
        }
    }
}
