//! Preserve source and runtime field grants across retained-workspace recovery.
use super::*;

pub(super) fn prepared_recovery_authorization(
    request: &PreparedRunRequest,
) -> RecoveryConnectionAuthorization {
    let source_connections: RunConnectionRequirements = request
        .source
        .as_ref()
        .and_then(|source| source.resolved.remote.as_ref())
        .map(|remote| {
            remote
                .connection_requirements()
                .into_iter()
                .map(|(key, fields)| (key, fields.into_iter().collect()))
                .collect()
        })
        .unwrap_or_default();
    let connections = openengine_cluster_protocol::run_connection_requirements_with_source(
        &request.intent.runtime,
        request.intent.environment.as_ref(),
        request.source.as_ref().map(|source| &source.resolved),
    )
    .into_iter()
    .map(|(key, fields)| (key, fields.into_iter().collect()))
    .collect();
    RecoveryConnectionAuthorization {
        direct_credentials: request.direct_credentials.clone(),
        connections,
        source_connections,
    }
}

pub(super) fn git_credentials_match_source_authority(
    credentials: Option<&openengine_cluster_protocol::GitTransportCredentials>,
    connections: &openengine_cluster_protocol::RunConnectionValues,
    authorization: &RecoveryConnectionAuthorization,
) -> bool {
    let Some(credentials) = credentials else {
        return true;
    };
    let Ok(values) = credentials.connection_values() else {
        return false;
    };
    authorization
        .source_connections
        .iter()
        .any(|(key, fields)| {
            values.field_names() == *fields
                && connections.get(key).is_some_and(|supplied| {
                    fields
                        .iter()
                        .all(|field| supplied.as_map().get(field) == values.as_map().get(field))
                })
        })
}

pub(super) fn connection_values_match_requirements(
    values: &openengine_cluster_protocol::RunConnectionValues,
    requirements: &RunConnectionRequirements,
) -> bool {
    values.iter().all(|(key, values)| {
        requirements
            .get(key)
            .is_some_and(|fields| values.as_map().keys().all(|name| fields.contains(name)))
    })
}
