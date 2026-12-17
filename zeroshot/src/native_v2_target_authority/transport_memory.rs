use openengine_cluster_protocol::{
    MEMORY_EXPORT_KIND, MemoryExportRequest, TargetMemoryExportDiscovery,
};
use super::{NativeV2TargetServer, TargetServerAccess};
use super::http::{HttpRequest, HttpResponse, not_found_response};

impl NativeV2TargetServer {
    /// Enables the inventory only on a standalone Direct listener with an explicit host store.
    pub fn with_memory_export(mut self) -> Result<Self, super::TargetAuthorityError> {
        if !matches!(self.access, TargetServerAccess::Direct(_))
            || !self.target.factory.supports_memory_export()
        {
            return Err(super::TargetAuthorityError::invalid(
                "memory export requires a configured standalone Direct listener",
            ));
        }
        self.memory_export_enabled = true;
        Ok(self)
    }

    pub(super) fn memory_export_discovery(&self) -> Option<TargetMemoryExportDiscovery> {
        self.memory_export_enabled
            .then(|| TargetMemoryExportDiscovery {
                kind: MEMORY_EXPORT_KIND.into(),
            })
    }

    pub(super) async fn handle_memory_export(&self, request: HttpRequest) -> HttpResponse {
        if !self.memory_export_enabled || !matches!(self.access, TargetServerAccess::Direct(_)) {
            return not_found_response();
        }
        let Ok(mut origin) = url::Url::parse(&self.oecp_endpoint) else {
            return not_found_response();
        };
        let scheme = if origin.scheme() == "wss" {
            "https"
        } else {
            "http"
        };
        if origin.set_scheme(scheme).is_err() {
            return not_found_response();
        }
        let authority = &origin[url::Position::BeforeHost..url::Position::AfterPort];
        let header = |name: &str| {
            if request.head.has_header(name) {
                request.head.header_exact(name).map(Some).ok_or(())
            } else {
                Ok(None)
            }
        };
        if !super::super::browser::accepts_same_origin_headers(
            &origin.origin().ascii_serialization(),
            authority,
            header,
        ) {
            return HttpResponse::problem(403, "origin_rejected", "memory export origin rejected");
        }
        if header("content-type")
            .ok()
            .flatten()
            .and_then(|value| value.split(';').next())
            != Some("application/json")
        {
            return HttpResponse::problem(415, "json_required", "send an application/json request");
        }
        if request.body.len() > openengine_cluster_protocol::MAX_MEMORY_EXPORT_REQUEST_BYTES {
            return HttpResponse::problem(
                400,
                "request.invalid",
                "memory export request exceeds 8 KiB",
            );
        }
        let input: MemoryExportRequest =
            match openengine_cluster_protocol::bounded_json_from_slice(&request.body) {
                Ok(input) => input,
                Err(_) => {
                    return HttpResponse::problem(
                        400,
                        "request.invalid",
                        "memory export request is malformed",
                    );
                }
            };
        if let Err(error) = input.validate() {
            return HttpResponse::problem(400, "request.invalid", error);
        }
        match self.target.factory.export_memory(input.clone()).await {
            Ok(result) if result.validate(&input).is_ok() => {
                HttpResponse::private_json(200, &result)
            }
            Err(crate::active_memory::ActiveMemoryError::AmbiguousRepository(ids)) => {
                HttpResponse::problem(
                    409,
                    "ambiguous_repository",
                    &format!("ambiguous repository; use --repository-id with one of: {ids}"),
                )
            }
            _ => HttpResponse::problem(
                503,
                "target.unavailable",
                "memory export storage or snapshot unavailable",
            ),
        }
    }
}
