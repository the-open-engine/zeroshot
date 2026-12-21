use super::*;

#[test]
fn source_registry_exact_lookup_and_errors_are_deterministic() {
    let reference = source_ref("source.github", 1);
    let provider = Arc::new(FakeSourceProvider::new(
        source_descriptor(reference.clone(), [SourceCapability::Read], []),
        SourceOperationInspection::Unobserved,
    ));
    let mut registry = SourceCodeProviderRegistry::new();
    registry.register(provider.clone()).assert_value();
    assert_eq!(
        registry.lookup(&reference).assert_value().descriptor(),
        provider.descriptor()
    );
    assert_eq!(
        registry.register(provider).assert_error(),
        SourceRegistryError::DuplicateRegistration {
            provider: reference.clone()
        }
    );
    assert_eq!(
        registry
            .lookup(&source_ref("source.bitbucket", 1))
            .err()
            .assert_value()
            .to_string(),
        "unknown source provider id source.bitbucket"
    );
    assert_eq!(
        registry
            .lookup(&source_ref("source.github", 2))
            .err()
            .assert_value(),
        SourceRegistryError::UnavailableVersion {
            provider: source_ref("source.github", 2)
        }
    );
    assert_eq!(
        registry
            .capability(
                &reference,
                &SourceProfileId::new("staging").assert_value(),
                SourceCapability::Read,
            )
            .assert_error(),
        SourceRegistryError::UnavailableProfile {
            provider: reference,
            profile: SourceProfileId::new("staging").assert_value()
        }
    );
}

#[tokio::test]
async fn unsupported_source_capability_is_rejected_before_fake_invocation() {
    let reference = source_ref("source.github", 1);
    let provider = Arc::new(FakeSourceProvider::new(
        source_descriptor(reference.clone(), [SourceCapability::Read], []),
        SourceOperationInspection::Unobserved,
    ));
    let mut registry = SourceCodeProviderRegistry::new();
    registry.register(provider.clone()).assert_value();
    let request = source_operation(canonical_repository(reference.clone()));
    let mut workspace = verified_workspace(&request);
    let error = registry
        .operate(&request, workspace.capability())
        .await
        .assert_error();
    assert_eq!(
        error,
        SourceCallError::Registry(SourceRegistryError::UnsupportedCapability {
            provider: reference,
            profile: source_profile(),
            capability: SourceCapability::Merge,
        })
    );
    assert_eq!(provider.inspect_calls.load(Ordering::SeqCst), 0);
    assert_eq!(provider.operation_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn inspect_before_repeat_invokes_only_from_proven_unobserved_state() {
    let reference = source_ref("source.github", 1);
    let provider = Arc::new(FakeSourceProvider::new(
        source_descriptor(
            reference.clone(),
            [SourceCapability::Merge],
            BTreeSet::new(),
        ),
        SourceOperationInspection::Pending,
    ));
    let mut registry = SourceCodeProviderRegistry::new();
    registry.register(provider.clone()).assert_value();
    let request = source_operation(canonical_repository(reference));
    let mut workspace = verified_workspace(&request);

    let applied = SourceOperationReceipt::Merge(provider.merge_receipt(&request));
    provider.set_inspection(SourceOperationInspection::Applied(Box::new(
        applied.clone(),
    )));
    assert_eq!(
        registry
            .operate(&request, workspace.capability())
            .await
            .assert_value(),
        applied
    );
    assert_eq!(provider.operation_calls.load(Ordering::SeqCst), 0);

    for inspection in [
        SourceOperationInspection::Pending,
        SourceOperationInspection::Conflict {
            observed_fingerprint: SourceOperationFingerprint::new(digest('c')).assert_value(),
        },
        SourceOperationInspection::Indeterminate {
            evidence: SourceFailureMessage::new("provider outcome unavailable").assert_value(),
        },
    ] {
        provider.set_inspection(inspection.clone());
        assert_eq!(
            registry
                .operate(&request, workspace.capability())
                .await
                .assert_error(),
            SourceCallError::UnsafeToInvoke { inspection }
        );
    }
    assert_eq!(provider.operation_calls.load(Ordering::SeqCst), 0);

    provider.set_inspection(SourceOperationInspection::Unobserved);
    assert!(matches!(
        registry
            .operate(&request, workspace.capability())
            .await
            .assert_value(),
        SourceOperationReceipt::Merge(_)
    ));
    assert_eq!(provider.operation_calls.load(Ordering::SeqCst), 1);

    let native_reference = source_ref("source.bitbucket", 1);
    let native = Arc::new(FakeSourceProvider::new(
        source_descriptor(
            native_reference.clone(),
            [SourceCapability::Merge],
            [SourceCapability::Merge],
        ),
        SourceOperationInspection::Pending,
    ));
    let mut native_registry = SourceCodeProviderRegistry::new();
    native_registry.register(native.clone()).assert_value();
    let native_request = source_operation(canonical_repository(native_reference));
    let mut native_workspace = verified_workspace(&native_request);
    for inspection in [
        SourceOperationInspection::Pending,
        SourceOperationInspection::Indeterminate {
            evidence: SourceFailureMessage::new("connection ended after submission").assert_value(),
        },
    ] {
        native.set_inspection(inspection.clone());
        assert_eq!(
            native_registry
                .operate(&native_request, native_workspace.capability())
                .await
                .assert_error(),
            SourceCallError::UnsafeToInvoke { inspection }
        );
    }
    assert_eq!(native.operation_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn materialization_uses_only_an_ephemeral_destination_handle() {
    let reference = source_ref("source.github", 1);
    let provider = Arc::new(FakeSourceProvider::new(
        source_descriptor(reference.clone(), [SourceCapability::Read], []),
        SourceOperationInspection::Unobserved,
    ));
    let mut registry = SourceCodeProviderRegistry::new();
    registry.register(provider).assert_value();
    let repository = canonical_repository(reference);
    let request = SourceMaterializeRequest::new(
        repository.clone(),
        SourceCredentialHandleId::new("source-lease").assert_value(),
        SourceRevisionId::new("head-sha").assert_value(),
    )
    .assert_value();
    // SAFETY: this harness is used only for the external provider contract and carries no path,
    // descriptor, or persisted workspace authority.
    let target = unsafe { SourceMaterializationContractHarness::new() };
    let receipt = registry
        .materialize(&request, target.destination())
        .await
        .assert_value();
    assert_eq!(target.write_count(), 1);
    assert_eq!(receipt.repository(), &repository);
}

use openengine_cluster_testkit::assertions::{AssertValue, AssertError};

#[tokio::test]
async fn applied_inspections_must_match_the_authoritative_request() {
    let source_reference = source_ref("source.github", 1);
    let repository = canonical_repository(source_reference.clone());
    let source_request = source_operation(repository.clone());
    let other_source_request = SourceOperationRequest::new(
        repository,
        SourceCredentialHandleId::new("source-lease-7").assert_value(),
        (
            source_request.workspace().clone(),
            SourceOperationId::new("different-operation").assert_value(),
        ),
        source_request.operation().clone(),
    )
    .assert_value();
    let mut source_workspace = verified_workspace(&source_request);
    let source = Arc::new(FakeSourceProvider::new(
        source_descriptor(source_reference, [SourceCapability::Merge], []),
        SourceOperationInspection::Unobserved,
    ));
    source.set_inspection(SourceOperationInspection::Applied(Box::new(
        SourceOperationReceipt::Merge(source.merge_receipt(&other_source_request)),
    )));
    let mut sources = SourceCodeProviderRegistry::new();
    sources.register(source.clone()).assert_value();
    assert!(matches!(
        sources
            .operate(&source_request, source_workspace.capability())
            .await,
        Err(SourceCallError::InvalidEvidence { .. })
    ));
    assert_eq!(source.operation_calls.load(Ordering::SeqCst), 0);
}
