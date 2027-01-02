//! Requirements of the complete executable tree, including non-selected branches.
use openengine_cluster_protocol::GraphNode;
use crate::{native_v2_request, native_v2_wait};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WorkflowNeeds {
    pub ask: bool,
    pub inbox: bool,
    pub timer: bool,
    pub artifacts: bool,
    pub answer_files: bool,
}

impl WorkflowNeeds {
    #[must_use]
    pub fn for_graph(root: &GraphNode) -> Self {
        let mut needs = Self {
            answer_files: native_v2_request::needs_live_file_inputs(root, true),
            ..Self::default()
        };
        needs.collect(root);
        needs
    }

    #[must_use]
    pub fn suspends(&self) -> bool {
        self.ask || self.inbox || self.timer
    }

    fn collect(&mut self, node: &GraphNode) {
        match node {
            GraphNode::Verifier(v) => {
                self.artifacts |= !v.artifacts.is_empty();
                match v.worker.as_str() {
                    native_v2_request::ASK_WORKER_REF => self.ask = true,
                    native_v2_request::inbox::INBOX_WORKER_REF => self.inbox = true,
                    native_v2_wait::WAIT_WORKER_REF => self.timer = true,
                    _ => {}
                }
            }
            GraphNode::Succeed(end) => self.artifacts |= !end.artifacts.is_empty(),
            _ => {
                for child in openengine_cluster_server::graph_verifier::graph_node_children(node) {
                    self.collect(child);
                }
            }
        }
    }
}
