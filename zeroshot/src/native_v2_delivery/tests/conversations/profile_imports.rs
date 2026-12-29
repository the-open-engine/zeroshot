use super::*;
use openengine_cluster_protocol::{GraphSpec, RunProfileName};

pub(super) fn expand(
    mut graph: GraphSpec,
    mut runtime: RuntimePlan,
    depth: usize,
) -> (GraphSpec, RuntimePlan) {
    let mut catalog = BTreeMap::new();
    for index in 0..depth {
        let name = format!("profile{index}");
        let initial_input = graph.initial_input.clone();
        let policy = graph.policy.clone();
        let mut parent_runtime = runtime.clone();
        parent_runtime.nodes_mut().clear();
        catalog.insert(RunProfileName::new(&name).unwrap(), (graph, runtime));
        graph = serde_json::from_value(json!({
            "profile":"openengine.graph.full/v1", "initialInput":initial_input,"policy":policy,
            "root":{"kind":"seq","name":"wrapper","state":initial_input,"promotedStatePaths":[],"children":[
                {"kind":"profile","name":format!("call{index}"),"profile":name},
                {"kind":"succeed","name":"complete","output":{"kind":"null"},"bindings":[]}
            ]}
        })).unwrap();
        runtime = parent_runtime;
    }
    crate::native_v2_admission::profile_expansion::expand_profile_imports(
        graph,
        runtime,
        None,
        |name| Ok(catalog.get(name).cloned()),
    )
    .unwrap()
}
