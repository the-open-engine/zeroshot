//! Registration and identification acceptance for the contributed Forgejo adapter.
use std::collections::BTreeSet;

use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

use crate::source_code_provider::adapters::core::{
    forge_credential_field, forge_identity, forge_identity_for,
};
use crate::source_code_provider::*;

use crate::source_code_provider::adapters::SourceAdapterContext;
use super::provider::ForgejoSourceProvider;
use super::{FORGEJO_CONNECTION, FORGEJO_PROVIDER_ID, FORGEJO_TOKEN_FIELD, register};

const BASE_URL: &str = "https://forge.example";
const REMOTE: &str = "https://forge.example/owner/name.git";
const REPOSITORY: &str = "owner/name";

fn provider() -> ForgejoSourceProvider {
    ForgejoSourceProvider::new(None).assert_value()
}

fn provider_reference() -> SourceProviderRef {
    SourceProviderRef::new(SourceProviderId::new(FORGEJO_PROVIDER_ID).assert_value(), 1)
        .assert_value()
}

fn identified(remote: &str, base: &str) -> Option<String> {
    provider()
        .repository_from_remote_at(remote, base)
        .map(|repository| repository.as_str().to_owned())
}

#[test]
fn descriptor_registers_the_declared_capabilities() {
    let provider = provider();
    let reference = provider_reference();
    assert_eq!(provider.descriptor().provider(), &reference);

    let profile = SourceProfileId::new("default").assert_value();
    let declared = provider.descriptor().profile(&profile).assert_value();
    let capabilities = [
        SourceCapability::Read,
        SourceCapability::Comment,
        SourceCapability::Push,
        SourceCapability::PullRequest,
        SourceCapability::Checks,
        SourceCapability::Merge,
    ]
    .into_iter()
    .collect::<BTreeSet<_>>();
    assert_eq!(declared.capabilities(), &capabilities);
    assert_eq!(provider.descriptor().profiles().len(), 1);
    for capability in [
        SourceCapability::Branch,
        SourceCapability::Commit,
        SourceCapability::AutoMerge,
        SourceCapability::MergeQueue,
    ] {
        assert!(
            !declared.supports(capability),
            "{capability:?} is not declared"
        );
    }

    let mut registry = SourceCodeProviderRegistry::new();
    register(
        &mut registry,
        SourceAdapterContext {
            source: None,
            transport: None,
        },
        None,
        None,
    )
    .assert_value();
    assert_eq!(
        registry.descriptor(&reference).assert_value(),
        provider.descriptor()
    );
    assert_eq!(
        register(
            &mut registry,
            SourceAdapterContext {
                source: None,
                transport: None
            },
            None,
            None
        )
        .assert_error(),
        SourceRegistryError::DuplicateRegistration {
            provider: reference,
        }
    );
}

#[test]
fn f2_identifies_the_same_repository_across_locators_on_the_selected_instance() {
    for remote in [
        "https://forge.example/owner/name.git",
        "https://forge.example/owner/name",
        "ssh://git@forge.example:2222/owner/name.git",
        "git@forge.example:owner/name.git",
    ] {
        assert_eq!(
            identified(remote, BASE_URL).as_deref(),
            Some(REPOSITORY),
            "{remote}"
        );
    }
}

#[test]
fn f3_identifies_under_an_installation_path_prefix() {
    assert_eq!(
        identified(
            "https://forge.example/git/owner/name.git",
            "https://forge.example/git"
        )
        .as_deref(),
        Some(REPOSITORY)
    );
}

#[test]
fn f4_refuses_other_hosts_deeper_paths_single_segments_and_invalid_bases() {
    for (remote, base) in [
        ("https://other.example/owner/name.git", BASE_URL),
        ("https://forge.example/owner/group/name.git", BASE_URL),
        ("https://forge.example/name.git", BASE_URL),
        (
            "https://forge.example/owner/name.git",
            "http://forge.example",
        ),
    ] {
        assert_eq!(identified(remote, base), None, "{remote} on {base}");
    }
}

#[test]
fn f5_keeps_default_host_selection_off() {
    let provider = provider();
    assert_eq!(provider.repository_from_remote(REMOTE), None);
    assert_eq!(
        provider.repository_from_remote("git@forge.example:owner/name.git"),
        None
    );
}

#[test]
fn f6_declares_connection_metadata_without_a_delivery_authority() {
    let provider = provider();
    assert_eq!(
        provider.default_forge_connection(),
        Some((FORGEJO_CONNECTION, FORGEJO_TOKEN_FIELD))
    );
    assert_eq!(
        forge_credential_field(FORGEJO_PROVIDER_ID).assert_value(),
        Some(FORGEJO_TOKEN_FIELD)
    );
    assert!(provider.delivery_authority().is_none());
    assert!(provider.comment_authority().is_none());
}

#[test]
fn f7_explicit_instance_identity_selects_the_provider_and_auto_selection_stays_off() {
    let base = openengine_cluster_protocol::SourceForgeBaseUrl::new(BASE_URL).assert_value();
    let remote = openengine_cluster_protocol::GitRemoteUrl::new(REMOTE).assert_value();
    let forge = forge_identity_for(&remote, FORGEJO_PROVIDER_ID, &base).assert_value();
    assert_eq!(forge.provider.as_str(), FORGEJO_PROVIDER_ID);
    assert_eq!(forge.repository.as_str(), REPOSITORY);
    assert_eq!(forge.base_url.as_ref(), Some(&base));
    assert!(forge_identity(&remote).assert_value().is_none());
}

fn forgejo_source() -> crate::native_v2_contract::ResolvedSource {
    serde_json::from_value(serde_json::json!({
        "repository": REPOSITORY,
        "branch": "main",
        "revision": "0123456789012345678901234567890123456789",
        "remote": {
            "url": REMOTE,
            "forge": {
                "provider": FORGEJO_PROVIDER_ID,
                "repository": REPOSITORY,
                "baseUrl": BASE_URL,
            },
        },
    }))
    .assert_value()
}

fn transport(
    environment: Option<std::collections::BTreeMap<String, String>>,
) -> crate::native_v2_delivery::transport::GitTransport {
    let directory = std::env::temp_dir();
    crate::native_v2_delivery::transport::GitTransport::new(
        crate::native_v2_delivery::transport::GitTransportConfig {
            git_program: "git".into(),
            workspace: directory.clone(),
            home_directory: directory.clone(),
            private_directory: directory,
            identity: None,
            local_environment: environment,
            deadline: std::time::Duration::from_secs(60),
        },
        REMOTE,
    )
}

fn selection(id: &str) -> SourceProviderRef {
    SourceProviderRef::new(SourceProviderId::new(id).assert_value(), 1).assert_value()
}

fn broken_network() -> std::collections::BTreeMap<String, String> {
    std::collections::BTreeMap::from([(
        "SSL_CERT_FILE".to_owned(),
        std::env::temp_dir()
            .join("zeroshot-missing-ca.pem")
            .to_string_lossy()
            .into_owned(),
    )])
}

#[test]
fn f8_a_git_only_selection_builds_no_forgejo_client() {
    let source = forgejo_source();
    let transport = transport(Some(broken_network()));
    let mut registry = SourceCodeProviderRegistry::new();
    register(
        &mut registry,
        SourceAdapterContext {
            source: Some(&source),
            transport: Some(&transport),
        },
        Some(&selection("source.git")),
        None,
    )
    .assert_value();
    let provider = registry.lookup(&provider_reference()).assert_value();
    assert!(provider.delivery_authority().is_none());
}

#[test]
fn f9_a_forgejo_selection_with_broken_network_settings_is_unavailable_delivery() {
    let source = forgejo_source();
    let transport = transport(Some(broken_network()));
    let mut registry = SourceCodeProviderRegistry::new();
    let error = register(
        &mut registry,
        SourceAdapterContext {
            source: Some(&source),
            transport: Some(&transport),
        },
        Some(&selection(FORGEJO_PROVIDER_ID)),
        None,
    )
    .assert_error();
    assert!(
        matches!(error, SourceRegistryError::UnavailableDelivery { .. }),
        "{error:?}"
    );
}

#[test]
fn f10_a_forgejo_selection_builds_the_delivery_authority() {
    let source = forgejo_source();
    let transport = transport(None);
    let mut registry = SourceCodeProviderRegistry::new();
    register(
        &mut registry,
        SourceAdapterContext {
            source: Some(&source),
            transport: Some(&transport),
        },
        Some(&selection(FORGEJO_PROVIDER_ID)),
        None,
    )
    .assert_value();
    let provider = registry.lookup(&provider_reference()).assert_value();
    assert!(provider.delivery_authority().is_some());
}

#[tokio::test]
async fn scoped_provider_identifies_inspects_and_materializes_the_admitted_source() {
    let mut source = forgejo_source();
    source.repository =
        openengine_cluster_protocol::SourceRepositoryId::new("workspace/alias").assert_value();
    let scoped = ForgejoSourceProvider::new(Some(&source)).assert_value();
    let metadata = provider();
    let credential = SourceCredentialHandleId::new("credential").assert_value();
    let identify = SourceIdentifyRepositoryRequest::new(
        provider_reference(),
        SourceProfileId::new("default").assert_value(),
        (
            SourceAccountId::new("workspace").assert_value(),
            credential.clone(),
        ),
        SourceRepositoryReference::new("workspace/alias").assert_value(),
    )
    .assert_value();
    let repository = scoped.identify_repository(&identify).await.assert_value();
    assert_eq!(repository.repository().as_str(), REPOSITORY);
    assert_eq!(
        metadata
            .identify_repository(&identify)
            .await
            .assert_error()
            .code(),
        SourceProviderFailureCode::InvalidRequest
    );

    let inspect =
        SourceInspectRepositoryRequest::new(repository.clone(), credential.clone()).assert_value();
    let inspection = scoped.inspect_repository(&inspect).await.assert_value();
    assert_eq!(inspection.repository(), &repository);
    assert_eq!(
        inspection.default_revision().as_str(),
        source.revision.as_str()
    );
    assert_eq!(
        metadata
            .inspect_repository(&inspect)
            .await
            .assert_error()
            .code(),
        SourceProviderFailureCode::InvalidRequest
    );

    let revision = SourceRevisionId::new(source.revision.as_str()).assert_value();
    let request = SourceMaterializeRequest::new(repository.clone(), credential, revision.clone())
        .assert_value();
    let destination = CheckoutFixture {
        revision: &revision,
        fail: false,
    };
    let receipt = scoped
        .materialize(&request, destination.scope())
        .await
        .assert_value();
    assert_eq!(receipt.repository(), &repository);
    assert_eq!(receipt.revision(), &revision);
    assert_eq!(receipt.content_digest().as_str(), "a".repeat(64));

    let refused = CheckoutFixture {
        revision: &revision,
        fail: true,
    };
    assert_eq!(
        scoped
            .materialize(&request, refused.scope())
            .await
            .assert_error()
            .code(),
        SourceProviderFailureCode::InvalidRequest,
    );
    assert_eq!(
        metadata
            .materialize(&request, destination.scope())
            .await
            .assert_error()
            .code(),
        SourceProviderFailureCode::InvalidRequest,
    );
}

struct CheckoutFixture<'a> {
    revision: &'a SourceRevisionId,
    fail: bool,
}

impl CheckoutFixture<'_> {
    fn scope(&self) -> SourceMaterializationDestination<'_> {
        SourceMaterializationDestination::new(self)
    }
}

#[async_trait::async_trait]
impl SourceMaterializationTarget for CheckoutFixture<'_> {
    async fn checkout_git(
        &self,
        request: SourceGitCheckout<'_>,
    ) -> Result<SourceContentDigest, SourceMaterializationError> {
        assert_eq!(request.remote, REMOTE);
        assert_eq!(request.branch, "main");
        assert_eq!(request.revision, self.revision);
        if self.fail {
            return Err(SourceMaterializationError);
        }
        Ok(SourceContentDigest::new("a".repeat(64)).assert_value())
    }

    fn is_available(&self) -> bool {
        true
    }

    fn write_file(&self, _name: &str, _contents: &[u8]) -> Result<(), SourceMaterializationError> {
        panic!("Forgejo must materialize by checking out Git");
    }
}
