use super::*;

impl IssueApi {
    pub(crate) fn with_test_endpoint(mut self, origin: &str) -> Self {
        let url = Url::parse(origin).unwrap();
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        self.endpoint = url;
        self
    }
}

#[test]
fn github_issue_api_routes_cloud_and_prefixed_server_instances() {
    use openengine_cluster_protocol::{SourceForgeBaseUrl, SourceForgeProviderId, SourceRepositoryId};

    for (base, endpoint, cloud) in [
        ("https://github.com", "https://api.github.com/", true),
        (
            "https://tenant.ghe.com",
            "https://api.tenant.ghe.com/",
            true,
        ),
        (
            "https://tenant.ghe.com:8443",
            "https://api.tenant.ghe.com:8443/",
            true,
        ),
        ("https://ghe.example", "https://ghe.example/api/v3", false),
        (
            "https://ghe.example:8443/services/git",
            "https://ghe.example:8443/services/git/api/v3",
            false,
        ),
        (
            "https://tenant.ghe.com.example/prefix",
            "https://tenant.ghe.com.example/prefix/api/v3",
            false,
        ),
    ] {
        let forge = SourceForgeIdentity {
            provider: SourceForgeProviderId::new(GITHUB_PROVIDER_ID).unwrap(),
            repository: SourceRepositoryId::new("acme/project").unwrap(),
            base_url: Some(SourceForgeBaseUrl::new(base).unwrap()),
        };
        let api = IssueApi::new(&forge, ForgeNetwork::default()).unwrap();
        assert_eq!(api.endpoint.as_str(), endpoint, "{base}");
        assert_eq!(api.cloud_github, cloud, "{base}");
    }
}
