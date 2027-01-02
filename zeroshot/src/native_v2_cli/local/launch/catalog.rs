use super::*;
use crate::native_v2_cli::{RunCommand, TargetRunIntent};
use openengine_cluster_protocol::{GraphSpec, RunProfileName, RuntimeEnvironment, RuntimePlan};
use std::collections::BTreeSet;

/// Private, nonsecret definitions retained across local controller replacement.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchCatalog {
    pub(in crate::native_v2_cli) profiles: BTreeMap<RunProfileName, RunProfile>,
    pub(in crate::native_v2_cli) environments: BTreeMap<RunProfileName, RuntimeEnvironment>,
}

impl LaunchCatalog {
    pub(in crate::native_v2_cli) fn into_option(self) -> Option<Box<Self>> {
        (!self.profiles.is_empty()).then(|| Box::new(self))
    }

    pub(in crate::native_v2_cli) async fn preflight(
        &mut self,
        intent: &TargetRunIntent,
        command: &RunCommand,
    ) -> Result<(), NativeV2CliError> {
        if command.target.is_some() {
            return Err(usage("a local launch catalog cannot be sent to a target"));
        }
        for definition in self.environments.values() {
            definition.validate().map_err(usage)?;
            crate::native_v2_local::validate_local_environment(Some(definition)).map_err(usage)?;
        }
        if serde_json::to_vec(&self).map_err(local_error)?.len()
            > openengine_cluster_protocol::MAX_REQUEST_DECLARATION_BYTES
        {
            return Err(usage("launch definitions exceed the request size limit"));
        }
        let store = LocalConnectionStore::new(default_local_state_root()?);
        let harnesses = crate::harnesses::HarnessRegistry::local();
        let sizes = crate::native_v2_hosting::host_run_sizes();
        for profile in self.profiles.values_mut() {
            crate::native_v2_candidate::materialize_provider_access(
                &mut profile.runtime,
                crate::native_v2_candidate::ProviderAccessPlacement::Local,
            )
            .map_err(usage)?;
            NativeV2Admission
                .validate_profile_with_context(
                    &profile.graph,
                    &profile.runtime,
                    crate::native_v2_admission::NativeV2AdmissionContext::new(
                        &harnesses,
                        DeliveryPolicy::Optional,
                    )
                    .with_run_sizes(&sizes),
                )
                .await
                .map_err(NativeV2CliError::InvalidRun)?;
        }
        let mut used = BTreeSet::new();
        for (graph, runtime) in std::iter::once((&intent.graph, &intent.runtime))
            .chain(self.profiles.values().map(|p| (&p.graph, &p.runtime)))
        {
            self.check_targets((graph, runtime), &store, &mut used)?;
        }
        if let Some(unused) = self.environments.keys().find(|key| !used.contains(*key)) {
            return Err(usage(format!("unused --bind-environment alias {unused}")));
        }
        if nodes(&intent.graph.root)
            .iter()
            .any(|node| node.worker.as_str() == openengine_cluster_protocol::HANDOFF_WORKER_REF)
        {
            store.resolve(
                &intent.runtime,
                intent.environment.as_ref(),
                &Default::default(),
            )?;
        }
        if nodes(&intent.graph.root).iter().any(|node| {
            node.launch
                .as_ref()
                .is_some_and(|l| matches!(l.workspace, LaunchWorkspace::ParentCheckout { .. }))
        }) {
            let selected = command.cwd.as_deref().unwrap_or(Path::new("."));
            if intent.workspace.is_some()
                || crate::native_v2_local::local_resolved_source(selected, Path::new("git"))
                    .map_err(usage)?
                    .1
                    .is_none()
            {
                return Err(usage("parent checkout requires a Git parent workspace"));
            }
        }
        Ok(())
    }

    fn check_targets(
        &self,
        (graph, runtime): (&GraphSpec, &RuntimePlan),
        store: &LocalConnectionStore,
        used: &mut BTreeSet<RunProfileName>,
    ) -> Result<(), NativeV2CliError> {
        for node in nodes(&graph.root) {
            let Some(launch) = node.launch.as_ref() else {
                continue;
            };
            let attached = node.worker.as_str() == openengine_cluster_protocol::HANDOFF_WORKER_REF;
            if launch.workspace.returns_changes()
                && crate::native_v2_request::handoff::reconciliation_binding(&graph.root, runtime)
                    .is_none()
            {
                return Err(usage(
                    "checkout and return requires a parent handoff reconciliation agent",
                ));
            }
            for (name, alias) in launch.candidates() {
                let child = self
                    .profiles
                    .get(name)
                    .ok_or_else(|| usage("child profile missing from local catalog"))?;
                let key = RunProfileName::new(alias.as_str()).map_err(usage)?;
                let definition = self
                    .environments
                    .get(&key)
                    .ok_or_else(|| usage(format!("missing --bind-environment {alias}=FILE")))?;
                used.insert(key);
                if attached
                    && (!runtime.workspace_checkpoints || !child.runtime.workspace_checkpoints)
                {
                    return Err(usage(
                        "Handoff requires workspaceCheckpoints on parent and child",
                    ));
                }
                if matches!(launch.workspace, LaunchWorkspace::Fresh)
                    && (!crate::native_v2_admission::delivery_capabilities(&child.graph.root)
                        .is_empty()
                        || nodes(&child.graph.root).iter().any(|n| {
                            n.launch.as_ref().is_some_and(|l| {
                                matches!(l.workspace, LaunchWorkspace::ParentCheckout { .. })
                            })
                        }))
                {
                    return Err(usage(
                        "a fresh workspace cannot support Git delivery or nested parent checkout",
                    ));
                }
                let mut runtime = child.runtime.clone();
                runtime.inherit_environment_size(Some(definition));
                crate::native_v2_admission::resolve_runtime_size(
                    &mut runtime,
                    &crate::native_v2_hosting::host_run_sizes(),
                )
                .map_err(NativeV2CliError::InvalidRun)?;
                store.resolve(&runtime, Some(definition), &Default::default())?;
            }
        }
        Ok(())
    }
}

fn usage(error: impl std::fmt::Display) -> NativeV2CliError {
    NativeV2CliError::Usage(error.to_string())
}
