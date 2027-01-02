//! Bind a direct submission once. Only shell credentials stay in the prepared request.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::PathBuf;

use openengine_cluster_protocol::{
    ConnectionKey, DeclaredConnections, DeclaredEnvironment, HarnessConfiguration,
    NodeRuntimeBinding, RunSubmission, RuntimeEnvironment, RuntimeLane, RuntimePlan,
    TargetExecutionCapabilities, run_connection_requirements,
};

use crate::native_v2_candidate::{ProviderAccessPlacement, materialize_provider_access};
use crate::native_v2_cli::{
    DirectCredentials, DirectTarget, NativeV2CliError, PreparedRunRequest,
    default_local_state_root, local::connections, support::invalid,
};
use super::super::credential_routing::{
    Checkout, Routes, github_checkout, github_fields, prefers_target_login, target_owns_checkout,
};

pub(super) struct Selection {
    pub(super) store: PathBuf,
    registration_id: String,
    target: TargetExecutionCapabilities,
    authored: BTreeSet<ConnectionKey>,
    logins: BTreeSet<RuntimeLane>,
}

impl Selection {
    pub(super) fn prepare(
        location: DirectTarget,
        runtime: &mut RuntimePlan,
        environment: Option<&RuntimeEnvironment>,
    ) -> Result<Self, NativeV2CliError> {
        let DirectTarget {
            registration_id,
            capabilities: target,
        } = location;
        let authored = run_connection_requirements(runtime, environment)
            .into_keys()
            .collect();
        let mut logins = BTreeSet::new();
        let original = runtime.clone();
        let default = original.lane();
        materialize_provider_access(runtime, ProviderAccessPlacement::Contained)
            .map_err(|error| invalid(&error.to_string()))?;
        for (resolved, binding) in runtime
            .execution_bindings_mut()
            .zip(original.execution_bindings())
        {
            let NodeRuntimeBinding::Agent { lane, .. } = binding else {
                continue;
            };
            let lane = lane.as_ref().unwrap_or(&default);
            if prefers_target_login(&target, binding, &default) && resolved != binding {
                *resolved = binding.clone();
                // Direct images need an explicit mode. Native targets retain their own login.
                if target.contained
                    && let NodeRuntimeBinding::Agent { harness_config, .. } = resolved
                {
                    *harness_config = Some(
                        HarnessConfiguration::new(
                            serde_json::json!({"options":{"auth":"chatgpt"}}),
                        )
                        .map_err(|error| invalid(&error.to_string()))?,
                    );
                }
                logins.insert(lane.clone());
            } else if binding
                .harness_config()
                .is_some_and(crate::native_v2_codex::is_chatgpt)
                && target.supports_login(lane)
            {
                logins.insert(lane.clone());
            }
        }
        Ok(Self {
            target,
            registration_id,
            store: default_local_state_root()?,
            authored,
            logins,
        })
    }

    pub(super) fn finish<F>(
        mut self,
        request: &mut PreparedRunRequest,
        outbound: &F,
    ) -> Result<(), NativeV2CliError>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut submission = crate::native_v2_local::local_submission(
            &request.intent,
            request
                .source
                .as_ref()
                .map(|source| source.resolved.clone()),
        );
        submission
            .context_sources
            .clone_from(&request.context_sources);
        crate::native_v2_admission::materialize_delivery_access(&mut submission)
            .map_err(NativeV2CliError::InvalidRun)?;
        let checkout = self.checkout(&submission, request.github_token.is_some())?;
        if checkout.is_some() {
            declare_push_access(&mut submission)?;
        }
        let remote = submission
            .source
            .as_ref()
            .and_then(|source| source.remote.as_ref());
        if let Some(key) = remote.and_then(|remote| remote.connection.as_ref()) {
            self.authored.insert(key.clone());
        }
        let mut routes = Routes {
            registration_id: self.registration_id,
            contained: self.target.contained,
            store: self.store,
            saved: BTreeMap::new(),
            target: BTreeMap::new(),
            logins: self.logins,
            checkout,
        };
        let required = submission.connection_requirements();
        // Existing explicit shell bindings win. Provider defaults must not pull in an ambient
        // shell variable when the selected executor already has the complete connection.
        let shell = required
            .iter()
            .filter(|(key, fields)| {
                self.authored.contains(*key)
                    || !self.target.supplies(key, fields)
                    || (fields.iter().any(|f| f.as_str() == "GH_TOKEN")
                        && outbound("GH_TOKEN").is_some())
            })
            .map(|(key, fields)| (key.clone(), fields.iter().cloned().collect()))
            .collect();
        request.connections = super::select_connection_requirements(shell, outbound)?;
        for (key, fields) in required {
            if let Some(values) = request.connections.get(&key) {
                if !values.as_map().keys().eq(fields.iter()) {
                    return Err(invalid(&format!(
                        "explicit connection {key} must supply all required fields"
                    )));
                }
            } else if self.target.supplies(&key, &fields) {
                routes.target.insert(key, fields);
            } else {
                routes.saved.insert(key, fields);
            }
        }
        // Git used for local revision lookup may have had its own saved credentials. Rebuild
        // this ephemeral wire field solely from what the caller supplied in the current shell.
        request.git_credentials =
            super::named_source::source_credentials(remote, &request.connections, &|_| None)?;
        request.direct_credentials = Some(DirectCredentials::freeze(&submission, routes)?);
        request.intent.runtime = submission.runtime;
        Ok(())
    }

    fn checkout(
        &self,
        submission: &RunSubmission,
        forwarded: bool,
    ) -> Result<Option<Checkout>, NativeV2CliError> {
        if forwarded || !submission.source.as_ref().is_some_and(github_checkout) {
            return Ok(None);
        }
        if target_owns_checkout(&self.target) {
            return Ok(Some(Checkout::Target));
        }
        Ok(connections::optional_github_token(&self.store)?.map(|_| Checkout::Saved))
    }
}

// A push-only graph has no forge API requirement. Give just its Git delivery binding the
// GitHub field when GitHub supplies transport auth. Checkout-only authority remains separate.
fn declare_push_access(submission: &mut RunSubmission) -> Result<(), NativeV2CliError> {
    if crate::native_v2_admission::delivery_mode(&submission.graph.root)
        != Some(crate::native_v2_delivery::DeliveryMode::Push)
    {
        return Ok(());
    }
    for binding in submission.runtime.nodes_mut().values_mut() {
        if let NodeRuntimeBinding::GitDelivery { connections, .. } = binding
            && connections.is_empty()
        {
            let (key, field) = github_fields()?;
            *connections = DeclaredEnvironment::new([field])
                .and_then(|fields| DeclaredConnections::single(key.as_str(), fields))
                .map_err(|error| invalid(&error.to_string()))?;
        }
    }
    Ok(())
}
