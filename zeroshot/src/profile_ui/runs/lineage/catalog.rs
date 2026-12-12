//! Group local execution records by committed recovery ownership.
use super::*;

pub(super) fn has_links(recovery: Option<&WorkspaceRecovery>) -> bool {
    recovery
        .is_some_and(|record| record.resumed_from.is_some() || record.successor_run_id.is_some())
}

/// During a physical listing the newest part appears before its original submission.
/// Defer that family until its root is reached, even across a physical page boundary.
#[derive(Default)]
pub(super) struct MenuFamilies {
    roots: HashMap<RunId, RunLineage>,
    members: HashSet<RunId>,
}

impl MenuFamilies {
    pub(super) async fn head(
        &mut self,
        source: &NativeRunHistory,
        entry: &RunHistorySummary,
    ) -> Result<Option<(RunId, usize)>, ApiError> {
        let id = &entry.run_id;
        if self.members.contains(id) {
            return Ok(None);
        }
        let family = match self.roots.remove(id) {
            Some(family) => family,
            None if source.needs_lineage_lookup(entry) => {
                RunLineage::resolve(id, |part| source.recovery(part))
                    .await
                    .map_err(lineage_error)?
            }
            None => return Ok(source.public_root(id).await.ok().map(|()| (id.clone(), 1))),
        };
        self.members.extend(family.parts().iter().skip(1).cloned());
        if family.root() == id {
            if source.public_root(id).await.is_err() {
                return Ok(None);
            }
            Ok(Some((family.current().clone(), family.parts().len())))
        } else {
            self.roots.insert(family.root().clone(), family);
            Ok(None)
        }
    }
}
