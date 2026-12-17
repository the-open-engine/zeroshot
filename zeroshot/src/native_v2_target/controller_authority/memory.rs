use openengine_cluster_protocol::{
    MemoryExportRequest, MemoryExportResponse, MEMORY_EXPORT_KIND, MEMORY_EXPORT_PATH,
    MAX_MEMORY_EXPORT_RESPONSE_BYTES,
};
use reqwest::header::{ACCEPT, CACHE_CONTROL, CONTENT_RANGE};
use super::{TargetHttpControlAuthority, TargetRecord, TargetAuthorityError, TargetAccess};
use super::contract::{authority_error, require_response_route};

impl TargetHttpControlAuthority {
    pub(super) async fn memory_export(
        &self,
        target: &TargetRecord,
        request: MemoryExportRequest,
    ) -> Result<MemoryExportResponse, TargetAuthorityError> {
        request.validate().map_err(authority_error)?;
        let (origin, wire) = self.discovery(target).await?;
        super::contract::validate_controller_discovery(&wire, target.access.authentication())?;
        if !wire
            .extensions
            .memory_export
            .as_ref()
            .is_some_and(|marker| marker.kind == MEMORY_EXPORT_KIND)
        {
            return Err(authority_error(
                "target does not advertise openengine.memory-export/v1",
            ));
        }
        let access = match target.access {
            TargetAccess::Direct => {
                self.require_no_machine_for_direct()?;
                None
            }
            TargetAccess::Hosted { .. } => {
                let auth = self.hosted_auth_descriptor(&origin, &wire)?;
                self.validate_hosted_metadata(&origin, &auth).await?;
                Some(self.access_token(target, &auth, &wire.audience).await?)
            }
        };
        // This protocol has one literal same-origin route; discovery cannot redirect credentials.
        let url = origin
            .join(MEMORY_EXPORT_PATH)
            .map_err(|_| authority_error("invalid memory export route"))?;
        let response = self
            .with_access(self.client.post(url.clone()), access.as_deref())?
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store")
            .json(&request)
            .send()
            .await
            .map_err(|error| TargetAuthorityError::request_failed("memory export", &error))?;
        self.invalidate_rejected_access(&response, access.as_ref())
            .await;
        require_response_route(&response, &url)?;
        if !response.status().is_success() {
            let error = super::contract::http_error(response, "memory export").await;
            return Err(match access.as_deref() {
                Some(access) => error.redact_secret(access),
                None => error,
            });
        }
        if response.status() != reqwest::StatusCode::OK
            || response.headers().contains_key(CONTENT_RANGE)
        {
            return Err(authority_error(
                "memory export requires a complete HTTP 200 response",
            ));
        }
        let result: MemoryExportResponse = super::contract::read_json_with_limit(
            response,
            "memory export",
            MAX_MEMORY_EXPORT_RESPONSE_BYTES,
        )
        .await?;
        result.validate(&request).map_err(authority_error)?;
        if let Some(name) = &request.repository {
            let keys = zeroshot_engine::native_v2_hosting::github_repository_keys(name)
                .map_err(|_| authority_error("invalid memory export repository"))?;
            if result.lessons.iter().any(|lesson| {
                !lesson
                    .repository_id
                    .as_ref()
                    .is_some_and(|id| keys.contains(id))
            }) {
                return Err(authority_error(
                    "memory export repository identity mismatch",
                ));
            }
        }
        Ok(result)
    }
}
