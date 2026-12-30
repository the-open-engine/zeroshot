use async_trait::async_trait;
use openengine_cluster_protocol::{
    HostedRunStreamFrame, RunForceParams, HostedRunListPageParams, RunLogEventNotification,
    RunLogsParams, RunStatusParams, RunWatchParams,
};
use reqwest::header::{ACCEPT, CACHE_CONTROL};
use reqwest::{RequestBuilder, Response, Url};
use serde::{Serialize, de::DeserializeOwned};

use super::contract::{
    HostedRunsDescriptor, StacksDescriptor, authority_error, http_error, read_success_json,
    read_success_json_with_limit, require_response_route,
};
use super::TargetHttpControlAuthority;
use super::access::AccessToken;
use zeroshot_engine::native_v2_cli::oecp::BoxedSubscription;
use zeroshot_engine::native_v2_cli::{
    CliRunForceResult, CliRunListResult, CliRunStatusResult, CliRunWatchEventNotification,
    CliSubscription, CliSubscriptionItem, NativeV2CliError,
};
use crate::native_v2_target::{TargetAccess, TargetAuthorityError, TargetRecord};

const INCLUDE_PROVIDER_RETRIES: &str = "x-zeroshot-include-provider-retries";
const NDJSON_MEDIA_TYPE: &str = "application/x-ndjson";
const MAX_STREAM_FRAME_BYTES: usize = 64 * 1024;

#[path = "hosted_runs/export_http.rs"]
mod export_http;
#[path = "hosted_runs/recovery_http.rs"]
mod recovery_http;
#[path = "hosted_runs/stacks_http.rs"]
mod stacks_http;

#[cfg(test)]
#[path = "hosted_runs/list_tests.rs"]
mod list_tests;
#[cfg(test)]
#[path = "hosted_runs/stream_tests.rs"]
mod stream_tests;

struct HostedRunSubscription<E> {
    response: Response,
    buffered: Vec<u8>,
    maximum_frame_bytes: usize,
    closed: bool,
    marker: std::marker::PhantomData<E>,
}

impl<E> HostedRunSubscription<E> {
    const fn new(response: Response, maximum_frame_bytes: usize) -> Self {
        Self {
            response,
            buffered: Vec::new(),
            maximum_frame_bytes,
            closed: false,
            marker: std::marker::PhantomData,
        }
    }
}

#[async_trait]
impl<E> CliSubscription<E> for HostedRunSubscription<E>
where
    E: DeserializeOwned + Send,
{
    async fn next(&mut self) -> Result<Option<CliSubscriptionItem<E>>, NativeV2CliError> {
        if self.closed {
            return Ok(None);
        }
        loop {
            if let Some(line) = self.take_line() {
                return self.decode(&line).map(Some);
            }
            if self.buffered.len() > self.maximum_frame_bytes {
                return Err(stream_error("hosted run stream frame is too large"));
            }
            if !self.read_more().await? {
                return Ok(None);
            }
        }
    }
}

impl<E> HostedRunSubscription<E>
where
    E: DeserializeOwned,
{
    fn take_line(&mut self) -> Option<Vec<u8>> {
        let line_end = self.buffered.iter().position(|byte| *byte == b'\n')?;
        let mut line = self.buffered.drain(..=line_end).collect::<Vec<_>>();
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Some(line)
    }

    async fn read_more(&mut self) -> Result<bool, NativeV2CliError> {
        let chunk = self
            .response
            .chunk()
            .await
            .map_err(|_| NativeV2CliError::Disconnected)?;
        match chunk {
            Some(chunk) => {
                self.buffered.extend_from_slice(&chunk);
                Ok(true)
            }
            None if self.buffered.is_empty() => Ok(false),
            None => Err(NativeV2CliError::Disconnected),
        }
    }

    fn decode(&mut self, line: &[u8]) -> Result<CliSubscriptionItem<E>, NativeV2CliError> {
        if line.is_empty() || line.len() > self.maximum_frame_bytes {
            return Err(stream_error("hosted run stream frame is malformed"));
        }
        match openengine_cluster_protocol::bounded_json_from_slice::<HostedRunStreamFrame<E>>(line)
            .map_err(|_| stream_error("hosted run stream frame is malformed"))?
        {
            HostedRunStreamFrame::Event { event } => Ok(CliSubscriptionItem::Event(event)),
            HostedRunStreamFrame::Closed { reason } => {
                self.closed = true;
                Ok(CliSubscriptionItem::Closed { reason })
            }
        }
    }
}

impl TargetHttpControlAuthority {
    async fn require_hosted_run_access(
        &self,
        target: &TargetRecord,
    ) -> Result<(HostedRunsDescriptor, AccessToken), TargetAuthorityError> {
        self.require_hosted_run_access_for(target, false).await
    }

    async fn require_hosted_run_access_for(
        &self,
        target: &TargetRecord,
        git_transport: bool,
    ) -> Result<(HostedRunsDescriptor, AccessToken), TargetAuthorityError> {
        if matches!(target.access, TargetAccess::Direct) {
            return Err(TargetAuthorityError::new(
                "direct target does not use hosted run lifecycle",
            ));
        }
        let (auth, controller) = self.descriptors(target).await?;
        let routes = auth.hosted_runs.clone();
        super::require_git_transport(&controller, git_transport)?;
        let access = self
            .access_token(target, &auth, &controller.audience)
            .await?;
        Ok((routes, access))
    }

    pub(super) async fn hosted_response(
        &self,
        request: (RequestBuilder, &AccessToken),
        operation: &'static str,
    ) -> Result<(Response, Url), TargetAuthorityError> {
        let (request, access) = request;
        let request = request.build().map_err(|_| {
            TargetAuthorityError::disconnected(format!("{operation} request failed"))
        })?;
        let expected = request.url().clone();
        let response = self
            .client
            .execute(request)
            .await
            .map_err(|error| TargetAuthorityError::request_failed(operation, &error))?;
        require_response_route(&response, &expected)?;
        self.invalidate_rejected_access(&response, Some(access))
            .await;
        Ok((response, expected))
    }

    pub(super) async fn hosted_json<T: DeserializeOwned>(
        &self,
        request: (RequestBuilder, &AccessToken),
        operation: &'static str,
        maximum_bytes: Option<usize>,
    ) -> Result<T, TargetAuthorityError> {
        let (response, expected) = self.hosted_response(request, operation).await?;
        if let Some(maximum_bytes) = maximum_bytes {
            read_success_json_with_limit(response, &expected, operation, maximum_bytes).await
        } else {
            read_success_json(response, &expected, operation).await
        }
    }

    async fn hosted_run_post<P: Serialize, T: DeserializeOwned>(
        &self,
        request: (Url, &AccessToken, P),
        operation: &'static str,
        maximum_bytes: Option<usize>,
    ) -> Result<T, TargetAuthorityError> {
        let (url, access, params) = request;
        let request = self
            .authorized(self.client.post(url), access)?
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store")
            .json(&params);
        self.hosted_json((request, access), operation, maximum_bytes)
            .await
    }

    pub(super) async fn hosted_get_json<T: DeserializeOwned>(
        &self,
        request: (RequestBuilder, &AccessToken),
        operation: &'static str,
        maximum_bytes: usize,
    ) -> Result<T, TargetAuthorityError> {
        let (request, access) = request;
        let request = self
            .authorized(request, access)?
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store");
        self.hosted_json((request, access), operation, Some(maximum_bytes))
            .await
    }

    async fn hosted_status_json(
        &self,
        request: (RequestBuilder, &AccessToken),
        operation: &'static str,
        maximum_bytes: Option<usize>,
    ) -> Result<CliRunStatusResult, TargetAuthorityError> {
        let (request, access) = request;
        let request = self
            .authorized(request, access)?
            .header(INCLUDE_PROVIDER_RETRIES, "true")
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store");
        self.hosted_json((request, access), operation, maximum_bytes)
            .await
    }

    async fn hosted_stream<E>(
        &self,
        request: (RequestBuilder, &AccessToken),
        operation: &'static str,
        maximum_frame_bytes: usize,
    ) -> Result<BoxedSubscription<E>, TargetAuthorityError>
    where
        E: DeserializeOwned + Send + 'static,
    {
        let (request, access) = request;
        let request = self
            .authorized(request, access)?
            .header(ACCEPT, NDJSON_MEDIA_TYPE)
            .header(CACHE_CONTROL, "no-store")
            .build()
            .map_err(|error| TargetAuthorityError::request_failed(operation, &error))?;
        let url = request.url().clone();
        let response = self
            .stream_client
            .execute(request)
            .await
            .map_err(|error| TargetAuthorityError::request_failed(operation, &error))?;
        require_response_route(&response, &url)?;
        self.invalidate_rejected_access(&response, Some(access))
            .await;
        if !response.status().is_success() {
            return Err(http_error(response, operation).await);
        }
        Ok(BoxedSubscription::new(HostedRunSubscription::new(
            response,
            maximum_frame_bytes,
        )))
    }
}

impl TargetHttpControlAuthority {
    pub(super) async fn hosted_run_list(
        &self,
        target: &TargetRecord,
        params: HostedRunListPageParams,
    ) -> Result<CliRunListResult, TargetAuthorityError> {
        params.validate().map_err(authority_error)?;
        let (routes, access) = self.require_hosted_run_access(target).await?;
        let url = routes.list_page_url(&params)?;
        let page: CliRunListResult = self
            .hosted_get_json(
                (
                    self.client
                        .get(url)
                        .header(INCLUDE_PROVIDER_RETRIES, "true"),
                    &access,
                ),
                "hosted run list",
                openengine_cluster_protocol::HOSTED_RUN_LIST_MAX_RESPONSE_BYTES,
            )
            .await?;
        page.validate(&params).map_err(authority_error)?;
        Ok(page)
    }

    pub(super) async fn hosted_run_status(
        &self,
        target: &TargetRecord,
        params: RunStatusParams,
    ) -> Result<CliRunStatusResult, TargetAuthorityError> {
        let (routes, access) = self.require_hosted_run_access(target).await?;
        let url = routes.status_url(&params.run_id)?;
        let url = selected_url(url, params.part_id.as_ref());
        self.hosted_status_json(
            (self.client.get(url), &access),
            "hosted run status",
            Some(openengine_cluster_protocol::MAX_REQUEST_RESPONSE_BYTES),
        )
        .await
    }

    pub(super) async fn hosted_run_watch(
        &self,
        target: &TargetRecord,
        params: RunWatchParams,
    ) -> Result<BoxedSubscription<CliRunWatchEventNotification>, TargetAuthorityError> {
        let (routes, access) = self.require_hosted_run_access(target).await?;
        let url = routes.watch_url(&params.run_id, params.from_cursor.as_ref())?;
        let url = selected_url(url, params.part_id.as_ref());
        self.hosted_stream(
            (
                self.stream_client
                    .get(url)
                    .header(INCLUDE_PROVIDER_RETRIES, "true"),
                &access,
            ),
            "hosted run watch",
            openengine_cluster_protocol::MAX_REQUEST_RESPONSE_BYTES,
        )
        .await
    }

    pub(super) async fn hosted_run_logs(
        &self,
        target: &TargetRecord,
        params: RunLogsParams,
    ) -> Result<BoxedSubscription<RunLogEventNotification>, TargetAuthorityError> {
        let (routes, access) = self.require_hosted_run_access(target).await?;
        let url = routes.logs_url(
            &params.run_id,
            params.from_cursor.as_ref(),
            params.execution.as_ref(),
        )?;
        let url = selected_url(url, params.part_id.as_ref());
        self.hosted_stream(
            (self.stream_client.get(url), &access),
            "hosted run logs",
            MAX_STREAM_FRAME_BYTES,
        )
        .await
    }

    pub(super) async fn hosted_run_force(
        &self,
        target: &TargetRecord,
        params: RunForceParams,
    ) -> Result<CliRunForceResult, TargetAuthorityError> {
        let (routes, access) = self.require_hosted_run_access(target).await?;
        let url = routes.force_url(&params.run_id)?;
        let body = match params.part_id {
            Some(part) => serde_json::json!({ "partId": part }),
            None => serde_json::json!({}),
        };
        self.hosted_status_json(
            (self.client.post(url).json(&body), &access),
            "hosted run force",
            None,
        )
        .await
    }
}

fn selected_url(mut url: Url, part: Option<&openengine_cluster_protocol::RunId>) -> Url {
    if let Some(part) = part {
        url.query_pairs_mut().append_pair("partId", part.as_str());
    }
    url
}

fn stream_error(message: &'static str) -> NativeV2CliError {
    NativeV2CliError::Target(message.to_owned())
}
