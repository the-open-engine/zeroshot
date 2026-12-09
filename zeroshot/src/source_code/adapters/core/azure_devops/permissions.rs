//! A comment can authorize repair only with a license and an effective Git Contribute grant.
//! Azure evaluates nested group membership, inheritance and denies for the named descriptor.
use serde::Deserialize;
use serde_json::Value;
use super::{
    Api, ApiRequest, List, SourceDeliveryCredential, SourceDeliveryError, comments::valid_actor,
    review::Repository,
};

const GIT_NAMESPACE: &str = "2e9eb7ed-3c0a-47d4-87c1-0ffdd275fd87";
const CONTRIBUTE: u64 = 4;

pub(super) async fn can_contribute(
    api: &Api,
    repo: &Repository,
    subject: (&str, &str),
    cred: SourceDeliveryCredential<'_>,
) -> Result<bool, SourceDeliveryError> {
    let (author, caller) = subject;
    if !super::urls::is_org(api.organization()) {
        // Server exposes permissions and license assignments separately. The current authenticated
        // actor can be checked directly; Services' per-user entitlement API is unavailable here.
        return if author == caller && valid_actor(caller) {
            caller_contribute(api, repo, cred).await
        } else {
            Ok(false)
        };
    }
    match effective_permission(api, repo, author, cred).await {
        Err(error) if error.api_status() == Some(403) && author == caller => {
            caller_contribute(api, repo, cred).await
        }
        // Restricted tokens can still deliver, but an inaccessible author's rights are unproven.
        Err(error) if matches!(error.api_status(), Some(403 | 404)) => Ok(false),
        result => result,
    }
}
fn repo_token(repo: &Repository) -> String {
    format!("repoV2/{}/{}", repo.project.id, repo.id)
}
async fn caller_contribute(
    api: &Api,
    repo: &Repository,
    cred: SourceDeliveryCredential<'_>,
) -> Result<bool, SourceDeliveryError> {
    let req = ApiRequest::get(&["_apis", "permissions", GIT_NAMESPACE, "4"])
        .query("tokens", repo_token(repo));
    let permissions: List<bool> = match api.json(req, cred).await {
        Err(e) if matches!(e.api_status(), Some(403 | 404)) => return Ok(false),
        res => res?,
    };
    Ok(permissions.value.as_slice() == [true])
}
async fn effective_permission(
    api: &Api,
    repo: &Repository,
    author: &str,
    cred: SourceDeliveryCredential<'_>,
) -> Result<bool, SourceDeliveryError> {
    if !valid_actor(author) {
        return Err(SourceDeliveryError::Rejected);
    }
    let identities: List<Identity> = api
        .json(
            ApiRequest::identity(&["_apis", "identities"]).query("identityIds", author),
            cred,
        )
        .await?;
    let Some(identity) = identities.value.first() else {
        return Ok(false);
    };
    if identities.value.len() != 1 || identity.id != author {
        return Err(SourceDeliveryError::identity(
            "Azure returned a different feedback author",
        ));
    }
    if !identity.active() {
        return Ok(false);
    }
    let grant: Value = api
        .json(
            ApiRequest::entitlement(&["_apis", "userentitlements", author]),
            cred,
        )
        .await?;
    if !licensed(
        &grant,
        identity,
        repo.project.visibility.as_deref() == Some("public"),
    ) {
        return Ok(false);
    }
    let token = repo_token(repo);
    let query = ApiRequest::get(&["_apis", "accesscontrollists", GIT_NAMESPACE])
        .query("token", token.clone())
        .query("descriptors", &identity.descriptor)
        .query("includeExtendedInfo", "true");
    let acls: List<Value> = api.json(query, cred).await?;
    Ok(grants(&acls.value, &token, &identity.descriptor))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    id: String,
    descriptor: String,
    subject_descriptor: Option<String>,
    is_active: bool,
    #[serde(default)]
    is_container: bool,
}
impl Identity {
    fn active(&self) -> bool {
        self.is_active
            && !self.is_container
            && !self.descriptor.is_empty()
            && self.descriptor.len() <= 2048
            && self
                .subject_descriptor
                .as_deref()
                .is_some_and(|d| !d.is_empty())
    }
}
fn licensed(grant: &Value, identity: &Identity, public: bool) -> bool {
    let user = &grant["user"];
    if grant["id"] != identity.id
        || user["subjectKind"] != "user"
        || user["descriptor"].as_str() != identity.subject_descriptor.as_deref()
    {
        return false;
    }
    let access = &grant["accessLevel"];
    access["status"] == "active"
        && (git_license(access) || (public && access["accountLicenseType"] == "stakeholder"))
}
fn git_license(access: &Value) -> bool {
    match access["licensingSource"].as_str() {
        Some("account" | "trial" | "auto" | "profile") => matches!(
            access["accountLicenseType"].as_str(),
            Some("express" | "advanced" | "professional" | "earlyAdopter")
        ),
        Some("msdn") => matches!(
            access["msdnLicenseType"].as_str(),
            Some(
                "professional"
                    | "platforms"
                    | "testProfessional"
                    | "premium"
                    | "ultimate"
                    | "enterprise"
            )
        ),
        _ => false,
    }
}
fn grants(acls: &[Value], token: &str, descriptor: &str) -> bool {
    let [acl] = acls else { return false };
    if acl["token"] != token {
        return false;
    }
    let ace = &acl["acesDictionary"][descriptor];
    if ace["descriptor"] != descriptor {
        return false;
    }
    let info = &ace["extendedInfo"];
    let allowed = info["effectiveAllow"].as_u64().unwrap_or(0);
    let denied = info.get("effectiveDeny").map_or(Some(0), Value::as_u64);
    allowed & CONTRIBUTE != 0 && denied.is_some_and(|mask| mask & CONTRIBUTE == 0)
}

#[cfg(test)]
mod tests {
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
        let base =
            openengine_cluster_protocol::SourceForgeBaseUrl::new(d.base_url.unwrap()).unwrap();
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
}
