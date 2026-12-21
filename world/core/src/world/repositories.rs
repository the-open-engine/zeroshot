//! Repository reads supplied by the host, independent of snapshot assembly.
use crate::{
    error::{Result, WorldError},
    host, repo,
};
use serde_json::Value;

pub use super::entries::RepoHead as RepositoryHead;

pub trait RepositoryReader: Send + Sync {
    fn head(&self, path: &str) -> Result<RepositoryHead>;
    fn local(&self, entry: &mut Value);
    fn complete(&self, entry: &mut Value, publish: &mut dyn FnMut(&Value));
}

#[derive(Default)]
pub struct GitRepositories;

impl RepositoryReader for GitRepositories {
    fn head(&self, path: &str) -> Result<RepositoryHead> {
        repo::repo_root(&host::expand_tilde(path))
            .map(super::entries::repo_head)
            .ok_or_else(|| WorldError::NotFound(format!("not a git repository: {path}")))
    }
    fn local(&self, entry: &mut Value) {
        super::entries::load_local_settlement(entry);
    }
    fn complete(&self, entry: &mut Value, publish: &mut dyn FnMut(&Value)) {
        crate::feeds::run_details::profiles::discover(entry);
        if let Some(root) = super::entries::history_root(entry).map(str::to_owned) {
            let state = repo::settlement::repo_settlement_progressive(&root, &mut |state| {
                super::entries::apply_settlement(entry, &state);
                publish(entry);
            });
            if let Some(state) = state {
                super::entries::apply_settlement(entry, &state);
            }
        }
    }
}
