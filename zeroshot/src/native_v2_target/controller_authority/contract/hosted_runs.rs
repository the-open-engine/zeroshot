use openengine_cluster_protocol::{
    Cursor, ExecutionRef, HOSTED_WORKSPACE_RECOVERY_KIND, RunId, TargetDiscoveryExtensions,
    TargetHostedRunRoutes, TargetHostedWorkspaceRecoveryRoutes,
};
use reqwest::Url;

#[path = "hosted_runs/stacks.rs"]
mod stacks;
pub(crate) use stacks::{StacksDescriptor, build_stacks_descriptor};

use super::{
    RunIdRouteSegment, authority_error, capability_base_url, compile_run_id_route_segments,
    validate_route_template,
};
use crate::native_v2_target::TargetAuthorityError;

use openengine_cluster_protocol::HOSTED_RUNS_KIND;

#[derive(Clone)]
pub(in super::super) struct HostedRunsDescriptor {
    base_url: Url,
    pub(in super::super) recovery_version:
        Option<openengine_cluster_protocol::HostedRecoveryVersion>,
    list_page: Option<Url>,
    status: HostedRunRoute,
    watch: HostedRunRoute,
    logs: HostedRunRoute,
    suspend: Option<HostedRunRoute>,
    vectors: Option<HostedRunRoute>,
    vector: Option<HostedRunRoute>,
    inbox_list: Option<HostedRunRoute>,
    inbox_show: Option<HostedRunRoute>,
    force: HostedRunRoute,
    resume: Option<HostedRunRoute>,
    checkpoints: Option<HostedRunRoute>,
    discard_workspace: Option<HostedRunRoute>,
    export_workspace: Option<HostedRunRoute>,
}

#[derive(Clone)]
struct HostedRunRoute {
    segments: Vec<RunIdRouteSegment>,
    query: Vec<HostedRunQuery>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum HostedRunQuery {
    FromCursor,
    Execution,
}

#[derive(Clone, Copy, Default)]
struct RouteValues<'a> {
    run_id: Option<&'a RunId>,
    from_cursor: Option<&'a Cursor>,
    execution: Option<&'a ExecutionRef>,
}

impl HostedRunsDescriptor {
    pub(in super::super) fn inbox_list_url(&self) -> Result<Url, TargetAuthorityError> {
        self.inbox_list
            .as_ref()
            .ok_or_else(|| authority_error("target does not advertise hosted_inbox list route"))?
            .expand(&self.base_url, RouteValues::default())
    }
    pub(in super::super) fn inbox_show_url(
        &self,
        run_id: &RunId,
    ) -> Result<Url, TargetAuthorityError> {
        self.inbox_show
            .as_ref()
            .ok_or_else(|| authority_error("target does not advertise hosted_inbox show route"))?
            .expand(
                &self.base_url,
                RouteValues {
                    run_id: Some(run_id),
                    ..RouteValues::default()
                },
            )
    }
    pub(in super::super) fn vector_url(
        &self,
        run_id: &RunId,
    ) -> Result<Option<Url>, TargetAuthorityError> {
        self.vector
            .as_ref()
            .map(|route| {
                route.expand(
                    &self.base_url,
                    RouteValues {
                        run_id: Some(run_id),
                        ..RouteValues::default()
                    },
                )
            })
            .transpose()
    }

    pub(in super::super) fn vectors_url(
        &self,
        run_id: &RunId,
    ) -> Result<Option<Url>, TargetAuthorityError> {
        self.vectors
            .as_ref()
            .map(|route| {
                route.expand(
                    &self.base_url,
                    RouteValues {
                        run_id: Some(run_id),
                        ..RouteValues::default()
                    },
                )
            })
            .transpose()
    }

    pub(in super::super) fn suspend_url(
        &self,
        run_id: &RunId,
    ) -> Result<Option<Url>, TargetAuthorityError> {
        self.suspend
            .as_ref()
            .map(|route| {
                route.expand(
                    &self.base_url,
                    RouteValues {
                        run_id: Some(run_id),
                        ..RouteValues::default()
                    },
                )
            })
            .transpose()
    }

    pub(in super::super) fn export_workspace_url(
        &self,
        run_id: &RunId,
    ) -> Result<Url, TargetAuthorityError> {
        let route = self.export_workspace.as_ref().ok_or_else(|| {
            authority_error("target does not advertise openengine.workspace-export/v1")
        })?;
        if matches!(run_id.as_str(), "." | "..") {
            return Err(authority_error(
                "workspace export run ID cannot be a dot path segment",
            ));
        }
        route.expand(
            &self.base_url,
            RouteValues {
                run_id: Some(run_id),
                ..RouteValues::default()
            },
        )
    }

    pub(in super::super) fn resume_url(&self, run_id: &RunId) -> Result<Url, TargetAuthorityError> {
        self.recovery_url(self.resume.as_ref(), run_id)
    }

    pub(in super::super) fn checkpoints_url(
        &self,
        run_id: &RunId,
    ) -> Result<Url, TargetAuthorityError> {
        self.recovery_url(self.checkpoints.as_ref(), run_id)
    }

    pub(in super::super) fn discard_workspace_url(
        &self,
        run_id: &RunId,
    ) -> Result<Url, TargetAuthorityError> {
        self.recovery_url(self.discard_workspace.as_ref(), run_id)
    }

    fn recovery_url(
        &self,
        route: Option<&HostedRunRoute>,
        run_id: &RunId,
    ) -> Result<Url, TargetAuthorityError> {
        route
            .ok_or_else(|| authority_error("target does not advertise hosted workspace recovery"))?
            .expand(
                &self.base_url,
                RouteValues {
                    run_id: Some(run_id),
                    ..RouteValues::default()
                },
            )
    }

    pub(in super::super) fn list_page_url(
        &self,
        params: &openengine_cluster_protocol::HostedRunListPageParams,
    ) -> Result<Url, TargetAuthorityError> {
        let mut url = self.list_page.clone().ok_or_else(|| authority_error(
            "hosted run list pagination is incompatible (requires zeroshot.hosted-run-list-page/v1 at /native-v2/run-list-page); upgrade the Zeroshot client and target together",
        ))?;
        params.validate().map_err(authority_error)?;
        url.query_pairs_mut()
            .append_pair("limit", &params.effective_limit().to_string());
        if let Some(cursor) = &params.cursor {
            url.query_pairs_mut().append_pair("cursor", cursor);
        }
        Ok(url)
    }

    pub(in super::super) fn status_url(&self, run_id: &RunId) -> Result<Url, TargetAuthorityError> {
        self.status.expand(
            &self.base_url,
            RouteValues {
                run_id: Some(run_id),
                ..RouteValues::default()
            },
        )
    }

    pub(in super::super) fn watch_url(
        &self,
        run_id: &RunId,
        from_cursor: Option<&Cursor>,
    ) -> Result<Url, TargetAuthorityError> {
        self.watch.expand(
            &self.base_url,
            RouteValues {
                run_id: Some(run_id),
                from_cursor,
                execution: None,
            },
        )
    }

    pub(in super::super) fn logs_url(
        &self,
        run_id: &RunId,
        from_cursor: Option<&Cursor>,
        execution: Option<&ExecutionRef>,
    ) -> Result<Url, TargetAuthorityError> {
        self.logs.expand(
            &self.base_url,
            RouteValues {
                run_id: Some(run_id),
                from_cursor,
                execution,
            },
        )
    }

    pub(in super::super) fn force_url(&self, run_id: &RunId) -> Result<Url, TargetAuthorityError> {
        self.force.expand(
            &self.base_url,
            RouteValues {
                run_id: Some(run_id),
                ..RouteValues::default()
            },
        )
    }
}

impl HostedRunRoute {
    fn expand(&self, base_url: &Url, values: RouteValues<'_>) -> Result<Url, TargetAuthorityError> {
        let mut url = base_url.clone();
        self.append_path(&mut url, values.run_id)?;
        self.append_query(&mut url, values);
        Ok(url)
    }

    fn append_path(
        &self,
        url: &mut Url,
        run_id: Option<&RunId>,
    ) -> Result<(), TargetAuthorityError> {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| authority_error("hosted run base URL is invalid"))?;
        path.pop_if_empty();
        for segment in &self.segments {
            let value = match segment {
                RunIdRouteSegment::Literal(segment) => segment.as_str(),
                RunIdRouteSegment::RunId => run_id
                    .ok_or_else(|| authority_error("hosted run route is incomplete"))?
                    .as_str(),
            };
            path.push(value);
        }
        Ok(())
    }

    fn append_query(&self, url: &mut Url, values: RouteValues<'_>) {
        if values.from_cursor.is_none() && values.execution.is_none() {
            return;
        }
        let mut query = url.query_pairs_mut();
        for variable in &self.query {
            match variable {
                HostedRunQuery::FromCursor => values.from_cursor.map(|cursor| {
                    query.append_pair("from_cursor", cursor.as_str());
                }),
                HostedRunQuery::Execution => values.execution.map(|execution| {
                    query.append_pair("execution", execution.as_str());
                }),
            };
        }
    }
}

pub(super) fn build_hosted_runs_descriptor(
    origin: &Url,
    extensions: &TargetDiscoveryExtensions,
) -> Result<HostedRunsDescriptor, TargetAuthorityError> {
    let wire = extensions.hosted_runs.as_ref().ok_or_else(|| {
        authority_error(format!("hosted target does not advertise {HOSTED_RUNS_KIND}; upgrade the Zeroshot client and target together to a release with the same wire contract"))
    })?;
    if wire.kind != HOSTED_RUNS_KIND {
        return Err(authority_error(format!(
            "hosted run discovery is incompatible (requires {HOSTED_RUNS_KIND}); upgrade the Zeroshot client and target together to a release with the same wire contract"
        )));
    }
    let base_url = capability_base_url(origin, &wire.base_url)?;
    let mut descriptor = compile_hosted_run_routes(base_url, &wire.route_templates)?;
    if let Some(page) = &extensions.hosted_run_list_page {
        // Compare the wire literals before URL normalization: even the legacy route is unsafe.
        if page.kind == openengine_cluster_protocol::HOSTED_RUN_LIST_PAGE_KIND
            && page.route == openengine_cluster_protocol::HOSTED_RUN_LIST_PAGE_ROUTE
        {
            descriptor.list_page = Some(
                descriptor
                    .base_url
                    .join(&page.route)
                    .map_err(|_| authority_error("hosted run list page route is invalid"))?,
            );
        }
    }
    if let Some(controls) = extensions.hosted_run_controls.as_ref() {
        if controls.kind != openengine_cluster_protocol::HOSTED_RUN_CONTROLS_KIND {
            return Err(authority_error(
                "hosted run controls discovery is incompatible",
            ));
        }
        let routes = &controls.route_templates;
        descriptor.suspend = Some(compile_hosted_run_route(&routes.suspend, true, &[])?);
        descriptor.vectors = Some(compile_hosted_run_route(&routes.vectors, true, &[])?);
        descriptor.vector = Some(compile_hosted_run_route(&routes.vector, true, &[])?);
    }
    if let Some(inbox) = &extensions.hosted_inbox {
        if inbox.kind != openengine_cluster_protocol::HOSTED_INBOX_KIND {
            return Err(authority_error("hosted inbox discovery is incompatible"));
        }
        descriptor.inbox_list = Some(compile_hosted_run_route(
            &inbox.route_templates.list,
            false,
            &[],
        )?);
        descriptor.inbox_show = Some(compile_hosted_run_route(
            &inbox.route_templates.show,
            true,
            &[],
        )?);
    }
    if let Some(recovery) = extensions.hosted_workspace_recovery.as_ref() {
        descriptor.recovery_version = match recovery.kind.as_str() {
            HOSTED_WORKSPACE_RECOVERY_KIND => {
                Some(openengine_cluster_protocol::HostedRecoveryVersion::V1)
            }
            openengine_cluster_protocol::HOSTED_WORKSPACE_RECOVERY_V2_KIND => {
                Some(openengine_cluster_protocol::HostedRecoveryVersion::V2)
            }
            _ => None,
        };
        if descriptor.recovery_version.is_some() {
            compile_recovery_routes(&mut descriptor, &recovery.route_templates)?;
        }
    }
    if let Some(export) = extensions.workspace_export.as_ref() {
        if export.kind == openengine_cluster_protocol::WORKSPACE_EXPORT_KIND {
            descriptor.export_workspace =
                Some(compile_hosted_run_route(&export.route_template, true, &[])?);
        }
    }
    Ok(descriptor)
}

fn compile_hosted_run_routes(
    base_url: Url,
    routes: &TargetHostedRunRoutes,
) -> Result<HostedRunsDescriptor, TargetAuthorityError> {
    // Keep validating the legacy list route, although paged listing never fetches it.
    compile_hosted_run_route(&routes.list, false, &[])?;
    Ok(HostedRunsDescriptor {
        base_url,
        recovery_version: None,
        list_page: None,
        status: compile_hosted_run_route(&routes.status, true, &[])?,
        watch: compile_hosted_run_route(&routes.watch, true, &[HostedRunQuery::FromCursor])?,
        logs: compile_hosted_run_route(
            &routes.logs,
            true,
            &[HostedRunQuery::FromCursor, HostedRunQuery::Execution],
        )?,
        suspend: None,
        vectors: None,
        vector: None,
        inbox_list: None,
        inbox_show: None,
        force: compile_hosted_run_route(&routes.force, true, &[])?,
        resume: None,
        checkpoints: None,
        discard_workspace: None,
        export_workspace: None,
    })
}

fn compile_recovery_routes(
    descriptor: &mut HostedRunsDescriptor,
    routes: &TargetHostedWorkspaceRecoveryRoutes,
) -> Result<(), TargetAuthorityError> {
    descriptor.resume = Some(compile_hosted_run_route(&routes.resume, true, &[])?);
    descriptor.checkpoints = Some(compile_hosted_run_route(&routes.checkpoints, true, &[])?);
    descriptor.discard_workspace = Some(compile_hosted_run_route(
        &routes.discard_workspace,
        true,
        &[],
    )?);
    Ok(())
}

fn compile_hosted_run_route(
    value: &str,
    requires_run_id: bool,
    expected_query: &[HostedRunQuery],
) -> Result<HostedRunRoute, TargetAuthorityError> {
    validate_route_template(value, "hosted run")?;
    let (path, query) = split_route_query(value)?;
    if query != expected_query {
        return Err(unsupported_variables());
    }
    let (segments, found_run_id) = compile_run_id_route_segments(path, "hosted run")?;
    if found_run_id != requires_run_id {
        return Err(unsupported_variables());
    }
    Ok(HostedRunRoute {
        segments,
        query: query.to_vec(),
    })
}

fn unsupported_variables() -> TargetAuthorityError {
    authority_error("hosted run route template declares unsupported variables")
}

fn split_route_query(value: &str) -> Result<(&str, Vec<HostedRunQuery>), TargetAuthorityError> {
    if let Some(path) = value.strip_suffix("{?from_cursor}") {
        return Ok((path, vec![HostedRunQuery::FromCursor]));
    }
    if let Some(path) = value.strip_suffix("{?from_cursor,execution}") {
        return Ok((
            path,
            vec![HostedRunQuery::FromCursor, HostedRunQuery::Execution],
        ));
    }
    if value.contains('?') {
        return Err(authority_error("hosted run route template is invalid"));
    }
    Ok((value, Vec::new()))
}

#[cfg(test)]
#[path = "hosted_runs/tests.rs"]
mod tests;
