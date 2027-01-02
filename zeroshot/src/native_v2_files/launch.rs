//! Stage declared filepath leaves only after the gateway verifies the dispatch.
use super::{FilePin, FileTransfer};
use crate::native_v2_request::launch::LaunchError;
use async_trait::async_trait;
use openengine_cluster_protocol::{FieldName, FileAddress, IdempotencyKey, RunId};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[async_trait]
pub trait RegisteredFiles: Send + Sync {
    async fn selected(&self) -> Result<BTreeSet<FieldName>, LaunchError>;
    async fn upload(&self, pin: &FilePin, bytes: FileTransfer) -> Result<(), LaunchError>;
    async fn download(&self, pin: &FilePin, bytes: &mut FileTransfer) -> Result<(), LaunchError>;
}

fn key(prefix: &str, value: &impl serde::Serialize) -> IdempotencyKey {
    let bytes = serde_json::to_vec(value).expect("typed file identity");
    IdempotencyKey::new(format!("{prefix}{:x}", Sha256::digest(bytes))).expect("bounded pin key")
}

/// Derive a sender pin independently on each side of the authenticated transport.
pub fn input_key(
    execution: &openengine_cluster_protocol::ExecutionRef,
    pointer: &str,
) -> IdempotencyKey {
    key("input-launch-", &(execution, pointer))
}

/// Bind a registered upload to the exact immutable publication receipt.
pub fn publication_key(name: &FieldName, address: &FileAddress) -> IdempotencyKey {
    key("input-final-", &(name, address))
}

/// Fixed by the accepted visit and the declared selection, independent of retry count.
pub fn result_key(child: &RunId, name: &FieldName) -> IdempotencyKey {
    key("accepted-handoff-", &(child, name))
}

use super::{
    FileAccess, WorkspaceFiles, inputs, new_transfer,
    publication::{FilePublication, RunFilePublisher},
};
use crate::native_v2_request::launch::{self, LaunchReply, LaunchVisit, RunLaunchController};
use crate::native_v2_runner::NodeRunner;
use openengine_cluster_protocol::{
    FilePath, FileSelection, GraphNode, PayloadType, PublishedFile, PublishedFiles, RecordField,
    RunFileInput,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{self, Seek},
    path::PathBuf,
    sync::Arc,
};

type Controller = Arc<dyn RunLaunchController>;

pub(crate) struct LaunchFiles {
    pub inner: Controller,
    pub files: WorkspaceFiles,
    pub workspace: PathBuf,
    pub run: RunId,
    pub owner: RunId,
    pub schemas: BTreeMap<openengine_cluster_protocol::NodeName, PayloadType>,
    pub materialize: Box<dyn Fn() -> io::Result<Vec<PathBuf>> + Send + Sync>,
    pub runner: Arc<dyn NodeRunner>,
}

pub(crate) fn schemas(
    root: &GraphNode,
) -> BTreeMap<openengine_cluster_protocol::NodeName, PayloadType> {
    launch::nodes(root)
        .into_iter()
        .filter_map(|node| {
            let PayloadType::Record { fields } = &node.input else {
                return None;
            };
            let (_, field) = fields.iter().find(|(name, _)| name.as_str() == "input")?;
            Some((node.name.clone(), field.value_type.clone()))
        })
        .collect()
}

impl WorkspaceFiles {
    fn launch_access(&self) -> FileAccess<'_> {
        FileAccess {
            target: &self.target,
            identity: &self.identity,
        }
    }

    fn launch_transfer(&self) -> io::Result<FileTransfer> {
        new_transfer(&self.directory.join("transfers"))
    }
}

impl LaunchFiles {
    fn outgoing(&self, visit: &LaunchVisit) -> Result<Vec<(FilePin, PathBuf)>, LaunchError> {
        let schema = self.schemas.get(&visit.node).ok_or(LaunchError::Obsolete)?;
        let roots = self
            .files
            .file_input_authority_roots(&self.owner)
            .map_err(|_| LaunchError::Unsupported)?;
        let mut selected = Vec::new();
        inputs::visit(
            schema,
            &mut visit.input.clone(),
            "",
            &mut |pointer, value| {
                let path = value.as_str().ok_or("expected a filepath")?;
                let source = super::filepath_source(&self.workspace, &roots, path)
                    .map_err(|_| "invalid launch filepath")?;
                let pin = FilePin {
                    run_id: self.run.clone(),
                    operation: input_key(&visit.execution, pointer),
                };
                selected.push((pin, source));
                Ok(())
            },
        )
        .map_err(|_| LaunchError::Unsupported)?;
        if selected.is_empty() {
            return Err(LaunchError::Obsolete);
        }
        Ok(selected)
    }

    async fn send(&self, visit: &LaunchVisit) -> Result<(), LaunchError> {
        for (pin, source) in self.outgoing(visit)? {
            let files = self.files.clone();
            let local = pin.clone();
            let registered = self.inner.registered_files();
            let direct = registered.is_none();
            let upload = tokio::task::spawn_blocking(move || -> io::Result<_> {
                let access = files.launch_access();
                if direct && files.host.pin_exists(&access, &local)? {
                    return Ok(None);
                }
                let mut bytes = files.launch_transfer()?;
                super::pack(&source, &mut bytes)?;
                bytes.rewind()?;
                if direct {
                    files.host.stage(&access, &local, &mut bytes)?;
                    return Ok(None);
                }
                Ok(Some(bytes))
            })
            .await
            .map_err(|_| LaunchError::Unavailable)?
            .map_err(|_| LaunchError::Unsupported)?;
            if let (Some(port), Some(bytes)) = (registered, upload) {
                port.upload(&pin, bytes).await?;
            }
        }
        Ok(())
    }

    async fn fetch(&self, pin: &FilePin) -> Result<(), LaunchError> {
        let Some(port) = self.inner.registered_files() else {
            return Ok(());
        };
        let access = self.files.launch_access();
        if self
            .files
            .host
            .pin_exists(&access, pin)
            .map_err(|_| LaunchError::Unsupported)?
        {
            return Ok(());
        }
        let mut bytes = self
            .files
            .launch_transfer()
            .map_err(|_| LaunchError::Unsupported)?;
        port.download(pin, &mut bytes).await?;
        bytes.rewind().map_err(|_| LaunchError::Unsupported)?;
        self.files
            .host
            .stage(&access, pin, &mut bytes)
            .map_err(|_| LaunchError::Unsupported)?;
        Ok(())
    }

    async fn install(
        &self,
        visit: &LaunchVisit,
        child: &RunId,
        output: &mut Value,
    ) -> Result<(), LaunchError> {
        let mut fields = BTreeMap::new();
        let mut selected = json!({});
        for name in &visit.launch.artifacts {
            let pin = FilePin {
                run_id: self.run.clone(),
                operation: result_key(child, name),
            };
            let expected = RunFileInput::Staged {
                run_id: pin.run_id.clone(),
                operation: pin.operation.clone(),
            };
            let value = serde_json::to_value(expected).map_err(|_| LaunchError::Obsolete)?;
            if output.get(name.as_str()) != Some(&value) {
                return Err(LaunchError::Obsolete);
            }
            self.fetch(&pin).await?;
            fields.insert(
                name.clone(),
                RecordField {
                    required: true,
                    value_type: PayloadType::Filepath,
                },
            );
            selected[name.as_str()] = value;
        }
        let key = IdempotencyKey::new(format!("handoff-{}", child.as_str()))
            .map_err(|_| LaunchError::Obsolete)?;
        let part = RunId::new(key.as_str());
        let roots = tokio::task::block_in_place(|| -> io::Result<_> {
            let frozen = self.files.freeze_answer_inputs(inputs::InputAdmission {
                run_id: &part,
                owner: &self.owner,
                key: &key,
                schema: &PayloadType::Record { fields },
                value: &selected,
                local_root: None,
            })?;
            for name in &visit.launch.artifacts {
                output[name.as_str()] = frozen.value[name.as_str()].clone();
            }
            (self.materialize)()
        })
        .map_err(|_| LaunchError::Unsupported)?;
        self.runner.replace_file_inputs(roots);
        Ok(())
    }
}

#[async_trait]
impl RunLaunchController for LaunchFiles {
    async fn sync(&self, visit: &LaunchVisit) -> Result<LaunchReply, LaunchError> {
        let mut reply = self.inner.sync(visit).await?;
        if matches!(reply, LaunchReply::UploadInputs) {
            self.send(visit).await?;
            reply = self.inner.sync(visit).await?;
        }
        if !visit.launch.artifacts.is_empty()
            && let LaunchReply::Succeeded { run_id, output } = &mut reply
        {
            self.install(visit, run_id, output).await?;
        }
        Ok(reply)
    }
    async fn abandon(&self, visit: &LaunchVisit) -> Result<(), LaunchError> {
        self.inner.abandon(visit).await
    }
    async fn reconcile(
        &self,
        retained: &[LaunchVisit],
        context: crate::native_v2_request::launch::Reconciliation,
    ) -> Result<(), LaunchError> {
        self.inner.reconcile(retained, context).await
    }
}

/// A registered target commits its ordinary immutable publication first. Only
/// selected final fields are copied through the registration's private route.
pub(crate) struct RegisteredPublisher {
    pub publisher: Arc<dyn RunFilePublisher>,
    pub controller: Controller,
    pub files: WorkspaceFiles,
}

#[async_trait]
impl RunFilePublisher for RegisteredPublisher {
    async fn publish(&self, request: FilePublication) -> io::Result<PublishedFiles> {
        let part = request
            .public_run_id
            .as_ref()
            .unwrap_or_else(|| request.owner.run_id())
            .clone();
        let final_output = matches!(request.owner, super::FilePublicationOwner::Final { .. });
        let receipt = self.publisher.publish(request).await?;
        if !final_output || receipt.is_empty() {
            return Ok(receipt);
        }
        let port = self
            .controller
            .registered_files()
            .ok_or_else(super::denied)?;
        for name in port.selected().await.map_err(io::Error::other)? {
            let Some(PublishedFile::Managed { address, .. }) = receipt.get(&name) else {
                return Err(super::denied());
            };
            let pin = FilePin {
                run_id: part.clone(),
                operation: publication_key(&name, address),
            };
            let selection = FileSelection {
                address: address.clone(),
                member: FilePath::new("").map_err(super::invalid)?,
            };
            let files = self.files.clone();
            let bytes = tokio::task::spawn_blocking(move || -> io::Result<_> {
                let mut bytes = files.launch_transfer()?;
                files
                    .host
                    .download(&files.launch_access(), &selection, &mut bytes)?;
                bytes.rewind()?;
                Ok(bytes)
            })
            .await
            .map_err(io::Error::other)??;
            port.upload(&pin, bytes).await.map_err(io::Error::other)?;
        }
        Ok(receipt)
    }
}
