//! A registration can consume files from its own org library and receive temporary,
//! run-scoped copies. The reverse connection never administers the library.
use openengine_cluster_protocol::{
    FileAddress, FilePath, FileRequest, FileScope, FileSelection, RunFileInput, RunId,
    TargetRunRequest, is_canonical_uuid_v7,
};
use super::{FileAccess, WorkspaceFiles, inputs};
use crate::native_v2_cli::{OptionalCapability as Cap, RunnerPolicy};

const STAGING: &str = ".zeroshot-staging";

#[derive(Clone, Copy)]
pub(crate) struct RunnerFiles {
    pub workspaces: bool,
    pub inputs: bool,
    pub library: bool,
}

impl RunnerFiles {
    pub(crate) fn new(policy: &RunnerPolicy, contained: bool) -> Self {
        Self {
            workspaces: !contained && policy.offers(Cap::RunWorkspaces),
            inputs: !contained && policy.offers(Cap::FileInputs),
            library: !contained && policy.offers(Cap::Files),
        }
    }

    fn permits(&self, run: &RunId, file: &FileSelection) -> bool {
        let address = &file.address;
        if !matches!(address.scope, FileScope::Org) || address.path.as_str().is_empty() {
            return false;
        }
        if address.path.as_str().split('/').next() == Some(STAGING) {
            self.inputs
                && staging_run(address).as_ref() == Some(run)
                && file.member.as_str().is_empty()
        } else {
            self.library
        }
    }

    pub(crate) fn validate(&self, request: &TargetRunRequest) -> Result<(), String> {
        let sub = &request.submission;
        let permitted = |selection: &FileSelection| self.permits(&request.run_id, selection);
        if let Some(workspace) = &sub.workspace {
            if !self.workspaces {
                return Err("runner does not support source-free workspaces".into());
            }
            if !workspace.seeds.iter().all(permitted) {
                return Err("runner cannot use these workspace seeds".into());
            }
        }
        inputs::visit(
            &sub.graph.initial_input,
            &mut sub.initial_input.clone(),
            "",
            &mut |_, value| match serde_json::from_value(value.clone()) {
                Ok(RunFileInput::Target { selection }) if permitted(&selection) => Ok(()),
                _ => Err("runner requires an authorized target file selection".into()),
            },
        )
    }
}

pub(super) fn staging_run(address: &FileAddress) -> Option<RunId> {
    if !matches!(address.scope, FileScope::Org) {
        return None;
    }
    let mut parts = address.path.as_str().split('/');
    if parts.next()? != STAGING {
        return None;
    }
    let id = RunId::new(parts.next()?);
    let index = parts.next()?;
    let _basename = parts.next()?;
    (is_canonical_uuid_v7(&id)
        && index.parse::<usize>().is_ok_and(|n| n.to_string() == index)
        && parts.next().is_none())
    .then_some(id)
}

pub(crate) fn permits_transfer(request: &FileRequest) -> bool {
    match request {
        FileRequest::Replace { address, .. } | FileRequest::Remove { address } => {
            staging_run(address).is_some()
        }
        _ => false,
    }
}

// Accepted inputs have independent pins. Reclaim abandoned transfers on reconnect
// and at attempt teardown, including when a successful submit lost its reply.
pub(crate) fn clear_staging(files: &WorkspaceFiles, run: Option<&RunId>) -> std::io::Result<()> {
    let access = FileAccess {
        target: &files.target,
        identity: &files.identity,
    };
    let prefix = run.map_or_else(
        || STAGING.to_owned(),
        |id| format!("{STAGING}/{}", id.as_str()),
    );
    let prefix = FilePath::new(prefix).map_err(super::invalid)?;
    for address in files.host.list(&access, FileScope::Org, &prefix)? {
        if staging_run(&address).is_some_and(|owner| run.is_none_or(|id| id == &owner)) {
            files.host.remove(&access, &address)?;
        }
    }
    Ok(())
}
