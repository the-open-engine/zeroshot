//! Resolve every potential destination from the same locked read as imports.
use super::*;
use crate::native_v2_cli::local::LaunchCatalog;
use crate::native_v2_request::launch::{nodes, validate_child};
use openengine_cluster_server::graph_verifier::{
    FULL_V1_MAX_GRAPH_DEPTH, FULL_V1_MAX_GRAPH_NODES, graph_node_children,
};

impl LocalRunProfileStore {
    pub(in crate::native_v2_cli) fn resolve_inline(
        &self,
        graph: GraphSpec,
        runtime: RuntimePlan,
    ) -> Result<(GraphSpec, RuntimePlan, LaunchCatalog), NativeV2CliError> {
        let stored = self.snapshot()?;
        let (graph, runtime) = expansion::expand(&stored, graph, runtime, None)?;
        let launches = collect(&stored, &graph, None)?;
        Ok((graph, runtime, launches))
    }
}

pub(super) fn collect(
    stored: &StoredProfiles,
    root: &GraphSpec,
    name: Option<&RunProfileName>,
) -> Result<LaunchCatalog, NativeV2CliError> {
    if nodes(&root.root).is_empty() {
        return Ok(Default::default());
    }
    let mut resolver = Resolver {
        stored,
        path: name.into_iter().cloned().collect(),
        catalog: Default::default(),
        count: 0,
        bytes: 0,
    };
    resolver.walk(root)?;
    Ok(resolver.catalog)
}

struct Resolver<'a> {
    stored: &'a StoredProfiles,
    path: Vec<RunProfileName>,
    catalog: LaunchCatalog,
    count: u64,
    bytes: usize,
}

fn count_nodes(node: &openengine_cluster_protocol::GraphNode) -> u64 {
    1 + graph_node_children(node)
        .into_iter()
        .map(count_nodes)
        .sum::<u64>()
}

impl Resolver<'_> {
    fn walk(&mut self, graph: &GraphSpec) -> Result<(), NativeV2CliError> {
        self.count += count_nodes(&graph.root);
        if self.path.len() as u64 > FULL_V1_MAX_GRAPH_DEPTH || self.count > FULL_V1_MAX_GRAPH_NODES
        {
            return Err(NativeV2CliError::Usage(
                "launch dependencies exceed graph depth or node limit".into(),
            ));
        }
        for node in nodes(&graph.root) {
            let Some(launch) = &node.launch else { continue };
            for (name, _) in launch.candidates() {
                if self.path.contains(name) {
                    return Err(NativeV2CliError::Usage(format!(
                        "cyclic launch dependency on {name}"
                    )));
                }
                if !self.catalog.profiles.contains_key(name) {
                    let mut child = profile(self.stored, name)?.ok_or_else(|| {
                        NativeV2CliError::Usage(format!(
                            "local launch profile {name} was not found"
                        ))
                    })?;
                    (child.graph, child.runtime) =
                        expansion::expand(self.stored, child.graph, child.runtime, Some(name))?;
                    self.bytes = self.bytes.saturating_add(
                        serde_json::to_vec(&child)
                            .map_err(|e| NativeV2CliError::Usage(e.to_string()))?
                            .len(),
                    );
                    if self.bytes > openengine_cluster_protocol::MAX_REQUEST_DECLARATION_BYTES {
                        return Err(NativeV2CliError::Usage(
                            "launch profile definitions exceed the request size limit".into(),
                        ));
                    }
                    self.path.push(name.clone());
                    self.walk(&child.graph)?;
                    self.path.pop();
                    self.catalog.profiles.insert(name.clone(), child);
                }
                validate_child(node, &self.catalog.profiles[name].graph)
                    .map_err(NativeV2CliError::Usage)?;
            }
        }
        Ok(())
    }
}
