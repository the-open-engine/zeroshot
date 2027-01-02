//! Graph values do not carry the invoking shell's unrestricted file authority.
use super::*;
use crate::native_v2_files::{
    filepath_source,
    inputs::{self, InputAdmission},
};
use crate::native_v2_cli::files::workspace_files;
use openengine_cluster_protocol::{
    PayloadType, PublishedFiles, PublishedFile, RecordField, FileSelection, RunFileInput,
};
use serde_json::Value;

pub(super) fn freeze_input(
    controller: &LocalController,
    child: &RunId,
    submission: &mut RunSubmission,
) -> ResultOf<Option<Value>> {
    let schema = &submission.graph.initial_input;
    if submission.initial_input.is_null()
        && matches!(schema,PayloadType::Record{fields} if fields.values().all(|f| !f.required))
    {
        submission.initial_input = serde_json::json!({});
    }
    if !inputs::has_file_inputs(schema, &submission.initial_input) {
        return Ok(None);
    }
    let files = workspace_files(&controller.backend.state_root)?;
    let roots = files
        .file_input_authority_roots(&controller.parent)
        .map_err(local_io)?;
    let mut value = submission.initial_input.clone();
    inputs::visit(schema, &mut value, "", &mut |_, leaf| {
        let path = leaf.as_str().ok_or("invalid launch file selection")?;
        filepath_source(&controller.workspace, &roots, path)
            .map_err(|_| "launch filepath outside accepted roots")?;
        Ok(())
    })
    .map_err(local_message)?;
    let frozen = files
        .freeze_file_inputs(InputAdmission {
            run_id: child,
            owner: child,
            key: &submission.submission_key,
            schema,
            value: &value,
            local_root: Some(&controller.workspace),
        })
        .map_err(|_| local_message("launch input could not be frozen"))?;
    if frozen.run_id != *child {
        return Err(local_message("launch file input owner changed"));
    }
    Ok(Some(std::mem::replace(
        &mut submission.initial_input,
        frozen.value,
    )))
}

pub(super) fn receive(
    backend: &LocalCliBackend,
    entry: &Entry,
    mut output: Value,
    artifacts: &PublishedFiles,
) -> ResultOf<Value> {
    let selected = &entry.intent.visit.launch.artifacts;
    if selected.is_empty() {
        return Ok(output);
    }
    let workspace = &entry.intent.workspace;
    let mut fields = BTreeMap::new();
    let mut value = serde_json::json!({});
    for name in selected {
        fields.insert(
            name.clone(),
            RecordField {
                required: true,
                value_type: PayloadType::Filepath,
            },
        );
        value[name.as_str()] = match artifacts.get(name) {
            Some(PublishedFile::Managed { address, .. }) if matches!(&address.scope, openengine_cluster_protocol::FileScope::Run{run_id} if *run_id==entry.child) => {
                serde_json::to_value(RunFileInput::Target {
                    selection: FileSelection {
                        address: address.clone(),
                        member: openengine_cluster_protocol::FilePath::new("")
                            .map_err(local_error)?,
                    },
                })
                .map_err(local_error)?
            }
            _ => return Err(local_message("required handoff artifact is unavailable")),
        };
    }
    let files = workspace_files(&backend.state_root)?;
    let parent = &entry.intent.visit.parent_run_id;
    let key =
        IdempotencyKey::new(format!("handoff-{}", entry.child.as_str())).map_err(local_error)?;
    let pin = RunId::new(uuid::Uuid::now_v7().to_string());
    let frozen = files
        .freeze_file_inputs(InputAdmission {
            run_id: &pin,
            owner: parent,
            key: &key,
            schema: &PayloadType::Record { fields },
            value: &value,
            local_root: Some(workspace),
        })
        .map_err(local_io)?;
    files
        .materialize_file_inputs(parent, false)
        .map_err(local_io)?;
    for name in selected {
        output[name.as_str()] = frozen.value[name.as_str()].clone();
    }
    Ok(output)
}
