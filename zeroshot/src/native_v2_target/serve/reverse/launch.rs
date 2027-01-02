//! Authenticated runner callbacks go only to the enrollment origin. The runner
//! credential stays in the serving process and is never supplied to a worker.
use super::{Client, Identity, API, TIMEOUT};
use crate::native_v2_request::{
    handoff::hosted::{GitLaunchPort, GitLaunchRequest, GitLaunchState},
    launch::{
        LaunchError, LaunchVisit, LaunchReply, RunLaunchController, LaunchFactory,
        RegisteredController,
    },
};
use openengine_cluster_protocol::RunId;
use std::sync::Arc;
use reqwest::StatusCode;

struct Controller {
    run: RunId,
    client: Client,
    token: Arc<str>,
    endpoint: String,
}

pub(super) fn factory(client: Client, identity: &Identity) -> LaunchFactory {
    let token: Arc<str> = Arc::from(identity.credential.token.as_str());
    let origin = identity.origin.clone();
    Arc::new(move |run: &RunId| {
        Arc::new(Controller {
            run: run.clone(),
            client: client.clone(),
            token: token.clone(),
            endpoint: format!("{origin}{API}/launch/{}", run.as_str()),
        })
    })
}

impl Controller {
    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        request: &impl serde::Serialize,
    ) -> Result<T, LaunchError> {
        let response = self
            .client
            .post(url)
            .timeout(TIMEOUT)
            .bearer_auth(self.token.as_ref())
            .json(request)
            .send()
            .await
            .map_err(|_| LaunchError::Unavailable)?;
        Self::checked(response)?
            .json()
            .await
            .map_err(|_| LaunchError::Unavailable)
    }
}

impl RegisteredController for Controller {}

#[async_trait::async_trait]
impl GitLaunchPort for Controller {
    async fn exchange(&self, request: &GitLaunchRequest) -> Result<GitLaunchState, LaunchError> {
        self.send(&format!("{}/git", self.endpoint), request).await
    }
}

#[async_trait::async_trait]
impl RunLaunchController for Controller {
    fn registered_files(&self) -> Option<&dyn RegisteredFiles> {
        Some(self)
    }
    async fn sync(&self, visit: &LaunchVisit) -> Result<LaunchReply, LaunchError> {
        self.send(
            &self.endpoint,
            &serde_json::json!({"visit":visit,"abandon":false}),
        )
        .await
    }
    async fn abandon(&self, visit: &LaunchVisit) -> Result<(), LaunchError> {
        self.send::<LaunchReply>(
            &self.endpoint,
            &serde_json::json!({"visit":visit,"abandon":true}),
        )
        .await
        .map(drop)
    }
}

use crate::native_v2_files::{FilePin, FileTransfer, launch::RegisteredFiles};
use openengine_cluster_protocol::{
    MAX_FILE_TRANSFER_BYTES, FieldName, FileRequest, TARGET_FILES_MEDIA_TYPE,
};
use std::{collections::BTreeSet, io::Write, time::Duration};

impl Controller {
    fn file_url(&self, key: &str) -> String {
        format!("{}/files/{key}", self.endpoint)
    }
    async fn transfer(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, LaunchError> {
        let response = request
            .timeout(Duration::from_secs(1800))
            .bearer_auth(self.token.as_ref())
            .send()
            .await
            .map_err(|_| LaunchError::Unavailable)?;
        Self::checked(response)
    }

    fn checked(response: reqwest::Response) -> Result<reqwest::Response, LaunchError> {
        match response.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(response),
            StatusCode::UNAUTHORIZED
            | StatusCode::FORBIDDEN
            | StatusCode::CONFLICT
            | StatusCode::GONE => Err(LaunchError::Obsolete),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT => {
                Err(LaunchError::Unavailable)
            }
            status if status.is_client_error() => Err(LaunchError::Unsupported),
            _ => Err(LaunchError::Unavailable),
        }
    }
}
#[async_trait::async_trait]
impl RegisteredFiles for Controller {
    async fn selected(&self) -> Result<BTreeSet<FieldName>, LaunchError> {
        self.transfer(self.client.get(self.file_url("selection")))
            .await?
            .json()
            .await
            .map_err(|_| LaunchError::Obsolete)
    }

    async fn upload(&self, pin: &FilePin, bytes: FileTransfer) -> Result<(), LaunchError> {
        use futures_util::{stream, StreamExt};
        use tokio::io::AsyncReadExt;
        if pin.run_id != self.run {
            return Err(LaunchError::Obsolete);
        }
        let header = serde_json::to_vec(&FileRequest::Stage {
            run_id: self.run.clone(),
            operation: pin.operation.clone(),
        })
        .map_err(|_| LaunchError::Unsupported)?;
        let mut prefix = (header.len() as u32).to_be_bytes().to_vec();
        prefix.extend(header);
        let file = bytes
            .as_file()
            .try_clone()
            .map_err(|_| LaunchError::Unavailable)?;
        let size = file.metadata().map_err(|_| LaunchError::Unavailable)?.len();
        if size > MAX_FILE_TRANSFER_BYTES {
            return Err(LaunchError::Unsupported);
        }
        let length = (prefix.len() as u64) + size;
        let first = stream::once(async move { Ok(prefix) });
        let file = tokio::fs::File::from_std(file);
        let chunks = stream::try_unfold((bytes, file), move |(guard, mut file)| {
            let mut buf = vec![0; 65536];
            async move {
                let read = file.read(&mut buf).await?;
                buf.truncate(read);
                Ok::<_, std::io::Error>((read != 0).then_some((buf, (guard, file))))
            }
        });
        let request = self
            .client
            .post(self.file_url(pin.operation.as_str()))
            .header(reqwest::header::CONTENT_TYPE, TARGET_FILES_MEDIA_TYPE)
            .header(reqwest::header::CONTENT_LENGTH, length)
            .body(reqwest::Body::wrap_stream(first.chain(chunks)));
        self.transfer(request).await.map(drop)
    }
    async fn download(&self, pin: &FilePin, bytes: &mut FileTransfer) -> Result<(), LaunchError> {
        if pin.run_id != self.run {
            return Err(LaunchError::Obsolete);
        }
        let mut response = self
            .transfer(self.client.get(self.file_url(pin.operation.as_str())))
            .await?;
        let mut remaining = response
            .content_length()
            .filter(|n| *n <= MAX_FILE_TRANSFER_BYTES)
            .ok_or(LaunchError::Unsupported)?;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| LaunchError::Unavailable)?
        {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or(LaunchError::Obsolete)?;
            bytes
                .write_all(&chunk)
                .map_err(|_| LaunchError::Unavailable)?;
        }
        if remaining != 0 {
            return Err(LaunchError::Unavailable);
        }
        Ok(())
    }
}
