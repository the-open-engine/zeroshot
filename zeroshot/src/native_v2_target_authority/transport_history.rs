//! Private capability boundary for the native, credential-free history projection.
use openengine_cluster_protocol::{
    is_canonical_uuid_v7, Cursor, RunId, RUN_LAUNCH_NAMES_HEADER, RUN_LAUNCH_NAMES_KIND,
};
use serde::Deserialize;

use super::NativeV2TargetServer;
use super::super::registered::Assignment;
use super::http::{HttpRequest, HttpResponse, invalid_request_response, not_found_response};
use crate::native_v2_observability::history::{self, HistoryError, RunHistoryService};

pub(super) const DEFINITION_PATH: &str = "/native-v2/history/definition";
pub(super) const PAGE_PATH: &str = "/native-v2/history/page";
const MAX_HISTORY_REQUEST_BYTES: usize = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DefinitionRequest {
    run_id: RunId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PageRequest {
    run_id: RunId,
    after: Option<Cursor>,
}

enum HistoryRequest {
    Definition(DefinitionRequest),
    Page(PageRequest),
}

impl HistoryRequest {
    fn parse(request: &HttpRequest) -> Result<Self, HttpResponse> {
        match request.path.as_str() {
            DEFINITION_PATH => match serde_json::from_slice::<DefinitionRequest>(&request.body) {
                Ok(value) if is_canonical_uuid_v7(&value.run_id) => Ok(Self::Definition(value)),
                _ => Err(invalid_request_response(
                    "history definition request is malformed",
                )),
            },
            PAGE_PATH => match serde_json::from_slice::<PageRequest>(&request.body) {
                Ok(value) if is_canonical_uuid_v7(&value.run_id) => Ok(Self::Page(value)),
                _ => Err(invalid_request_response(
                    "history page request is malformed",
                )),
            },
            _ => Err(not_found_response()),
        }
    }

    async fn respond(
        self,
        history: &RunHistoryService,
        assignment: Option<Assignment>,
        launch_names: bool,
    ) -> HttpResponse {
        let result = match self {
            Self::Definition(request) => {
                let definition = match assignment {
                    Some(assignment) => assignment.definition(history).await,
                    None => history.definition(&request.run_id).await,
                };
                definition.map(|value| {
                    let body = if launch_names {
                        value
                    } else {
                        value.without_launch_names()
                    };
                    HttpResponse::private_json(200, &body)
                })
            }
            Self::Page(request) => {
                let page = match assignment {
                    Some(assignment) => assignment.page(history, request.after).await,
                    None => history.page(&request.run_id, request.after).await,
                };
                page.map(|value| HttpResponse::private_json(200, &value))
            }
        };
        result.unwrap_or_else(history_error)
    }
}

impl NativeV2TargetServer {
    pub(super) async fn handle_history(&self, request: HttpRequest) -> HttpResponse {
        // Hosted target-wide authentication is deliberately insufficient for this per-run export.
        if !matches!(self.access, super::TargetServerAccess::Registered(_))
            && let Err(response) = self.authenticate_private_control(&request.head).await
        {
            return response;
        }
        if request.body.len() > MAX_HISTORY_REQUEST_BYTES {
            return invalid_request_response("history request exceeds its byte limit");
        }
        let parsed = match HistoryRequest::parse(&request) {
            Ok(parsed) => parsed,
            Err(response) => return response,
        };
        let Some(controller) = self.target.history_controller().await else {
            return history_error(history::unavailable());
        };
        let launch_names =
            request.head.header_exact(RUN_LAUNCH_NAMES_HEADER) == Some(RUN_LAUNCH_NAMES_KIND);
        let assignment = if matches!(self.access, super::TargetServerAccess::Registered(_)) {
            let id = match &parsed {
                HistoryRequest::Definition(request) => &request.run_id,
                HistoryRequest::Page(request) => &request.run_id,
            };
            match Assignment::load(&controller, id).await {
                Ok(assignment) => Some(assignment),
                Err(error) if error.code == openengine_cluster_protocol::NOT_FOUND => {
                    return history_error(history::not_found());
                }
                Err(_) => return history_error(history::unavailable()),
            }
        } else {
            None
        };
        parsed
            .respond(
                &controller.observations().history(),
                assignment,
                launch_names,
            )
            .await
    }
}

fn history_error(error: HistoryError) -> HttpResponse {
    HttpResponse::problem(error.status, error.code.as_str(), &error.message)
}
