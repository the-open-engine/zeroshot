use super::*;

#[test]
fn server_collection_preserves_virtual_directory_and_port() {
    let base = SourceForgeBaseUrl::new("https://azure.test:8443/tfs/DefaultCollection").unwrap();
    let project = format!("{base}/My%20Project");
    assert_eq!(
        project_reference(&project),
        Some((base.clone(), "My Project".into()))
    );
    let repo = format!("{project}/_git/App");
    assert_eq!(
        repo_reference(&repo),
        Some((base.clone(), "My Project/App".into()))
    );
    for url in [
        format!("{repo}/pullrequest/2"),
        format!("{project}/_workitems/edit/3"),
    ] {
        assert_eq!(
            discussion(&url).unwrap().base_url.as_deref(),
            Some(base.as_str())
        );
    }
    assert!(is_collection(&base));
    assert!(!is_org(&base));
}

#[test]
fn hosted_urls_cannot_drop_untrusted_port_or_adopt_nested_collection() {
    for url in [
        "https://dev.azure.com:8443/acme/p/_git/r",
        "https://dev.azure.com/other/acme/p/_git/r",
    ] {
        assert!(repo_reference(url).is_none());
    }
    assert!(repo_reference("https://dev.azure.com/acme/_git/r").is_some());
}
