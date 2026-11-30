//! OpenCode stores credentials and every conversation in one database. Its native transfer
//! commands export just one session and bind the imported history to the invoking workspace.

use std::io;
use std::path::{Path, PathBuf};

use tokio::io::AsyncWriteExt;

use crate::native_v2_capsule::provider_process::{
    apply_execution_environment, ProviderFile, ProviderProcess,
};
use crate::native_v2_contract::{NodeRuntimeBinding, SessionScope};
use crate::native_v2_runner::conversations::{
    ConversationFormat, ConversationLayout, MAX_CONVERSATION_BYTES, valid_id,
};
use crate::native_v2_runner::{LiveOutput, LiveOutputStream, NodeRunnerError};

use super::{OpenCodeSession, store};

const TRANSFER_FAILED: &str = "OpenCode native conversation transfer failed";

pub(super) const FILE: &str = "zeroshot-session.json";
// Earlier profiles stored credentials and transcripts in one database.
pub(super) const FORMAT: ConversationFormat = ConversationFormat {
    harness: "opencode",
    check: |source| {
        (source.files.as_slice() == [Path::new(FILE)])
            .then_some(())
            .ok_or("checkpoint has no portable OpenCode session export")
    },
};

pub(super) fn layout(home: &Path) -> ConversationLayout {
    ConversationLayout {
        format: FORMAT,
        storage: home.to_owned(),
        select: |root, _| match std::fs::symlink_metadata(root.join(FILE)) {
            Ok(info) if info.is_file() => Ok(vec![PathBuf::from(FILE)]),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            _ => Err(io::ErrorKind::InvalidData.into()),
        },
        relocate: None,
    }
}

impl store::TransferRequest<'_> {
    async fn launch(&self, args: &[&str]) -> Result<ProviderProcess, NodeRunnerError> {
        // These operations need only the private store, working directory and native executable.
        let mut environment = self.adapter.config.base_environment.clone_values();
        let home = self.files.home().to_str().ok_or_else(transfer_error)?;
        environment.insert("HOME".into(), home.into());
        #[cfg(windows)]
        environment.insert("USERPROFILE".into(), home.into());
        environment.insert(
            "TMPDIR".into(),
            self.files.scratch_text().map_err(|_| transfer_error())?,
        );
        environment.insert("OPENCODE_DISABLE_PROJECT_CONFIG".into(), "1".into());
        environment.insert("OPENCODE_DISABLE_AUTOUPDATE".into(), "1".into());
        environment.insert("OPENCODE_DISABLE_MODELS_FETCH".into(), "1".into());
        environment.insert("OPENCODE_DISABLE_LSP_DOWNLOAD".into(), "1".into());
        apply_execution_environment(&mut environment, self.invocation)?;
        for (name, value) in store::private_environment(self.files.home())? {
            environment.insert(name.into(), value);
        }
        store::open_store_process(*self, &environment, args, TRANSFER_FAILED).await
    }

    pub(super) async fn restore_conversation(
        &self,
        session: &OpenCodeSession,
    ) -> Result<(), NodeRunnerError> {
        let staged = session
            .core
            .stage_conversation(
                Some(layout(self.files.home())),
                self.invocation,
                self.control,
            )
            .await?;
        // A failed or interrupted new turn must never re-publish the previous transcript.
        session.core.record_conversation(None, None).await;
        let Some(metadata) = staged else {
            return Ok(());
        };
        match self.import(&metadata.id).await {
            Ok(()) => {
                *session.id.lock().await = Some(metadata.id);
                self.control.mark_conversation_restored();
            }
            Err(NodeRunnerError::DriverDetail(_)) => {
                self.control.emit(LiveOutput::new(LiveOutputStream::System, format!(
                    "node {} starts a new conversation: OpenCode could not import the saved session",
                    self.invocation.node.reference.node.as_str()
                ))?).await?;
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    async fn import(&self, id: &str) -> Result<(), NodeRunnerError> {
        let file = self.files.home().join(FILE);
        let mut process = self
            .launch(&[
                "session",
                "import",
                "--standalone",
                file.to_str().ok_or_else(transfer_error)?,
            ])
            .await?;
        let mut ok = process.close_stdin().await.is_ok();
        let mut stdout = process.detach_stdout();
        let expected = format!("Imported session: {id}");
        let mut reply = Vec::new();
        while let Some(chunk) = stdout.recv().await {
            if ok && reply.len() + chunk.as_slice().len() <= expected.len() + 2 {
                reply.extend_from_slice(chunk.as_slice());
            } else {
                ok = false;
            }
        }
        // A native import conflict also exits zero. Only the import acknowledgement confirms
        // that this fresh store now owns the expected conversation in its successor workspace.
        store::wait_store_process(&mut process, TRANSFER_FAILED).await?;
        if ok
            && std::str::from_utf8(&reply)
                .is_ok_and(|s| s.trim_end_matches(['\r', '\n']) == expected)
        {
            Ok(())
        } else {
            Err(transfer_error())
        }
    }

    pub(super) async fn save_conversation(
        &self,
        session: &OpenCodeSession,
    ) -> Result<(), NodeRunnerError> {
        if !self.control.prepares_conversation_checkpoints()
            || self.invocation.auxiliary
            || !matches!(
                self.invocation.node.binding,
                NodeRuntimeBinding::Agent {
                    session_scope: SessionScope::NodeInstance,
                    ..
                }
            )
        {
            return Ok(());
        }
        let Some(id) = session.id.lock().await.clone().filter(|id| valid_id(id)) else {
            return Ok(());
        };
        match self.export(&id).await {
            Ok(()) => session.core.record_conversation(Some(id), None).await,
            // The checkpoint reports an unavailable conversation while the worker keeps its result.
            Err(NodeRunnerError::DriverDetail(_)) => (),
            Err(error) => return Err(error),
        }
        Ok(())
    }

    async fn export(&self, id: &str) -> Result<(), NodeRunnerError> {
        let staged = ProviderFile::new(self.files.home(), FILE).map_err(|_| transfer_error())?;
        let mut sink = tokio::fs::File::from_std(staged.writer().map_err(|_| transfer_error())?);
        let mut process = self
            .launch(&["session", "export", "--standalone", id])
            .await?;
        let written = write_export(&mut process, &mut sink).await;
        store::wait_store_process(&mut process, TRANSFER_FAILED).await?;
        written?;
        drop(sink);
        if self.control.is_cancelled() {
            return Err(NodeRunnerError::Cancelled);
        }
        staged.publish().map_err(|_| transfer_error())?;
        Ok(())
    }
}

/// Drain the complete native output even if staging fails, so cleanup can still settle.
async fn write_export(
    process: &mut ProviderProcess,
    sink: &mut tokio::fs::File,
) -> Result<(), NodeRunnerError> {
    let mut writable = process.close_stdin().await.is_ok();
    let mut stdout = process.detach_stdout();
    let mut size = 0_u64;
    while let Some(chunk) = stdout.recv().await {
        size = size.saturating_add(chunk.as_slice().len() as u64);
        if writable {
            writable =
                size <= MAX_CONVERSATION_BYTES && sink.write_all(chunk.as_slice()).await.is_ok();
        }
    }
    if !writable || size == 0 {
        return Err(transfer_error());
    }
    sink.flush().await.map_err(|_| transfer_error())
}

fn transfer_error() -> NodeRunnerError {
    NodeRunnerError::DriverDetail(TRANSFER_FAILED.to_owned())
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
