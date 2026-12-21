use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use zeroshot_engine::source_code_provider::*;

fn digest(character: char) -> String {
    std::iter::repeat_n(character, 64).collect()
}
fn source_workspace(character: char) -> SourceWorkspaceId {
    SourceWorkspaceId::new(digest(character)).assert_value()
}

fn review() -> SourceReviewIdentity {
    SourceReviewIdentity::new(
        SourceReviewId::new("review-7").assert_value(),
        SourceBranchId::new("main").assert_value(),
        SourceBranchId::new("delivery/7").assert_value(),
    )
    .assert_value()
}

fn satisfied_policy() -> SourceRequiredPolicy {
    SourceRequiredPolicy::new(
        SourcePolicyDigest::new(digest('9')).assert_value(),
        BTreeMap::from([(
            SourceCheckId::new("required/build").assert_value(),
            SourceCheckConclusion::Satisfied,
        )]),
    )
    .assert_value()
}

struct ContractWorkspace {
    identity: SourceWorkspaceId,
    runtime_marker: (),
}

impl ContractWorkspace {
    fn capability(&mut self) -> SourceWorkspaceCapability<'_> {
        // SAFETY: this test-only marker is the runtime handle for exactly `identity`.
        unsafe {
            SourceWorkspaceCapability::from_verified_contract_test(
                self.identity.clone(),
                &mut self.runtime_marker,
            )
        }
    }
}

fn verified_workspace(request: &SourceOperationRequest) -> ContractWorkspace {
    ContractWorkspace {
        identity: request.workspace().clone(),
        runtime_marker: (),
    }
}

fn source_ref(id: &str, version: u32) -> SourceProviderRef {
    SourceProviderRef::new(SourceProviderId::new(id).assert_value(), version).assert_value()
}

fn source_profile() -> SourceProfileId {
    SourceProfileId::new("production").assert_value()
}

fn source_descriptor(
    reference: SourceProviderRef,
    capabilities: impl IntoIterator<Item = SourceCapability>,
    native: impl IntoIterator<Item = SourceCapability>,
) -> SourceProviderDescriptor {
    SourceProviderDescriptor::new(
        reference,
        BTreeMap::from([(
            source_profile(),
            SourceProfileDescriptor::new(
                capabilities.into_iter().collect(),
                native.into_iter().collect(),
            )
            .assert_value(),
        )]),
    )
    .assert_value()
}

fn canonical_repository(reference: SourceProviderRef) -> CanonicalRepository {
    CanonicalRepository::new(
        reference,
        source_profile(),
        SourceAccountId::new("open-engine").assert_value(),
        SourceRepositoryId::new("the-open-engine/zeroshot").assert_value(),
    )
    .assert_value()
}

fn source_operation(repository: CanonicalRepository) -> SourceOperationRequest {
    SourceOperationRequest::new(
        repository,
        SourceCredentialHandleId::new("source-lease-7").assert_value(),
        (
            source_workspace('7'),
            SourceOperationId::new("merge-7").assert_value(),
        ),
        SourceOperation::Merge {
            review: review(),
            expected_base: SourceRevisionId::new("base-sha").assert_value(),
            expected_head: SourceRevisionId::new("head-sha").assert_value(),
            checked_revision: SourceRevisionId::new("head-sha").assert_value(),
            policy: satisfied_policy(),
        },
    )
    .assert_value()
}

struct FakeSourceProvider {
    descriptor: SourceProviderDescriptor,
    inspection: Mutex<SourceOperationInspection>,
    operation_result: Mutex<Option<SourceOperationReceipt>>,
    identify_calls: AtomicUsize,
    inspect_calls: AtomicUsize,
    operation_calls: AtomicUsize,
}

impl FakeSourceProvider {
    fn new(descriptor: SourceProviderDescriptor, inspection: SourceOperationInspection) -> Self {
        Self {
            descriptor,
            inspection: Mutex::new(inspection),
            operation_result: Mutex::new(None),
            identify_calls: AtomicUsize::new(0),
            inspect_calls: AtomicUsize::new(0),
            operation_calls: AtomicUsize::new(0),
        }
    }

    fn set_inspection(&self, inspection: SourceOperationInspection) {
        *self.inspection.lock().assert_value() = inspection;
    }

    fn set_operation_result(&self, receipt: SourceOperationReceipt) {
        *self.operation_result.lock().assert_value() = Some(receipt);
    }

    fn merge_receipt(&self, request: &SourceOperationRequest) -> SourceMergeReceipt {
        assert!(matches!(request.operation(), SourceOperation::Merge { .. }));
        SourceMergeReceipt::new(
            request.clone(),
            SourceRevisionId::new("integrated-sha").assert_value(),
        )
        .assert_value()
    }
}

#[async_trait]
impl SourceCodeProvider for FakeSourceProvider {
    fn descriptor(&self) -> &SourceProviderDescriptor {
        &self.descriptor
    }

    async fn identify_repository(
        &self,
        request: &SourceIdentifyRepositoryRequest,
    ) -> Result<CanonicalRepository, SourceProviderFailure> {
        self.identify_calls.fetch_add(1, Ordering::SeqCst);
        Ok(CanonicalRepository::new(
            request.provider().clone(),
            request.profile().clone(),
            request.account().clone(),
            SourceRepositoryId::new(request.reference().as_str()).assert_value(),
        )
        .assert_value())
    }

    async fn inspect_repository(
        &self,
        request: &SourceInspectRepositoryRequest,
    ) -> Result<SourceRepositoryInspection, SourceProviderFailure> {
        Ok(SourceRepositoryInspection::new(
            request.repository().clone(),
            SourceRevisionId::new("head-sha").assert_value(),
            Vec::new(),
        )
        .assert_value())
    }

    async fn materialize(
        &self,
        request: &SourceMaterializeRequest,
        destination: SourceMaterializationDestination<'_>,
    ) -> Result<SourceMaterializationReceipt, SourceProviderFailure> {
        destination
            .write_file("materialized", b"provider-contract")
            .assert_value_with("the engine-owned contract target accepts bounded writes");
        Ok(SourceMaterializationReceipt::new(
            request.repository().clone(),
            request.revision().clone(),
            SourceContentDigest::new(digest('b')).assert_value(),
        )
        .assert_value())
    }

    async fn inspect_operation(
        &self,
        _request: &SourceOperationRequest,
    ) -> Result<SourceOperationInspection, SourceProviderFailure> {
        self.inspect_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.inspection.lock().assert_value().clone())
    }

    async fn operate(
        &self,
        request: &SourceOperationRequest,
        _workspace: SourceWorkspaceCapability<'_>,
    ) -> Result<SourceOperationReceipt, SourceProviderFailure> {
        self.operation_calls.fetch_add(1, Ordering::SeqCst);
        let receipt = self
            .operation_result
            .lock()
            .assert_value()
            .clone()
            .unwrap_or_else(|| SourceOperationReceipt::Merge(self.merge_receipt(request)));
        *self.inspection.lock().assert_value() =
            SourceOperationInspection::Applied(Box::new(receipt.clone()));
        Ok(receipt)
    }
}

#[path = "provider_contracts/cases.rs"]
mod cases;
#[path = "provider_contracts/merge_evidence.rs"]
mod merge_evidence;

use openengine_cluster_testkit::assertions::{AssertValue};
