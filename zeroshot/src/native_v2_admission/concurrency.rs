use openengine_cluster_protocol::{GraphNode, MapNode, NodeName};

use super::NativeV2AdmissionError;
use crate::native_v2_delivery::DeliveryMode;

#[derive(Default)]
struct PossibleWriters<'a> {
    writer: Option<&'a NodeName>,
    delivery: Option<&'a NodeName>,
    git_return: Option<&'a NodeName>,
}

impl<'a> PossibleWriters<'a> {
    fn append(&mut self, other: Self) {
        self.writer = self.writer.or(other.writer);
        self.delivery = self.delivery.or(other.delivery);
        self.git_return = self.git_return.or(other.git_return);
    }

    fn before_return(&self, later: &Self) -> Result<(), NativeV2AdmissionError> {
        if let Some((delivery, writer)) = self.delivery.zip(later.git_return) {
            return Err(NativeV2AdmissionError::ConcurrentDelivery {
                delivery: delivery.clone(),
                writer: writer.clone(),
            });
        }
        Ok(())
    }
}

// Ordinary writers share the candidate. Trusted delivery must have exclusive mutation authority
// before committing or publishing; rejecting only the final receipt would be too late.
pub(super) fn validate_delivery_concurrency(
    node: &GraphNode,
) -> Result<(), NativeV2AdmissionError> {
    possible_writers(node).map(|_| ())
}

fn possible_writers(node: &GraphNode) -> Result<PossibleWriters<'_>, NativeV2AdmissionError> {
    match node {
        GraphNode::Step(step) => Ok(PossibleWriters {
            writer: Some(&step.name),
            ..Default::default()
        }),
        GraphNode::Verifier(verifier)
            if verifier.worker.as_str()
                == crate::native_v2_issue_delivery::ISSUE_DELIVERY_WORKER_REF =>
        {
            Ok(PossibleWriters::default())
        }
        GraphNode::Verifier(verifier) => {
            let delivery = (DeliveryMode::from_worker(&verifier.worker).is_some()
                || verifier.worker.as_str()
                    == crate::native_v2_comment_delivery::COMMENT_DELIVERY_WORKER_REF)
                .then_some(&verifier.name);
            Ok(PossibleWriters {
                writer: Some(&verifier.name),
                delivery,
                git_return: verifier
                    .launch
                    .as_ref()
                    .filter(|launch| launch.workspace.returns_changes())
                    .map(|_| &verifier.name),
            })
        }
        GraphNode::Seq(group) => {
            let mut previous = PossibleWriters::default();
            for child in group.children.as_slice() {
                let next = possible_writers(child)?;
                previous.before_return(&next)?;
                previous.append(next);
            }
            Ok(previous)
        }
        GraphNode::Choice(group) => collect_writers(
            group
                .branches
                .as_slice()
                .iter()
                .map(|branch| &branch.node)
                .chain(group.otherwise.as_deref()),
            false,
        ),
        GraphNode::Par(group) => {
            let writers = collect_writers(group.branches.as_slice().iter(), true)?;
            // Even a return earlier in the delivery branch waits until the outer join.
            writers.before_return(&writers)?;
            Ok(writers)
        }
        GraphNode::Loop(group) => {
            let writers = possible_writers(&group.body)?;
            if group.max_iterations.get() > 1 || group.max_iterations_input.is_some() {
                writers.before_return(&writers)?;
            }
            Ok(writers)
        }
        GraphNode::Map(group) => map_writers(group),
        GraphNode::Profile(profile) => match profile.body.as_deref() {
            Some(body) => possible_writers(body),
            None => Ok(PossibleWriters::default()),
        },
        GraphNode::Succeed(_) | GraphNode::Fail(_) => Ok(PossibleWriters::default()),
    }
}

fn collect_writers<'a>(
    nodes: impl Iterator<Item = &'a GraphNode>,
    parallel: bool,
) -> Result<PossibleWriters<'a>, NativeV2AdmissionError> {
    let mut combined = PossibleWriters::default();
    for node in nodes {
        let next = possible_writers(node)?;
        if parallel {
            let overlap = combined
                .delivery
                .zip(next.writer)
                .or_else(|| next.delivery.zip(combined.writer));
            if let Some((delivery, writer)) = overlap {
                return Err(NativeV2AdmissionError::ConcurrentDelivery {
                    delivery: delivery.clone(),
                    writer: writer.clone(),
                });
            }
        }
        combined.append(next);
    }
    Ok(combined)
}

fn map_writers(group: &MapNode) -> Result<PossibleWriters<'_>, NativeV2AdmissionError> {
    let writers = possible_writers(&group.body)?;
    if let Some(delivery) = writers.delivery {
        return Err(NativeV2AdmissionError::ConcurrentMapDelivery {
            map: group.name.clone(),
            delivery: delivery.clone(),
        });
    }
    Ok(writers)
}
