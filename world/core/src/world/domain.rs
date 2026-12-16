//! Collector domains. Snapshot v1 projects towns and attached pipelines into factories[].
use crate::{feeds::FactoryBinding, repo};

/// A repository settlement selects one checkout for folders and Git history.
#[derive(Clone)]
pub(super) struct Town {
    pub root: String,
    pub checkout: Option<String>,
    pub base: String,
    pub branch: Option<String>,
}
impl Town {
    pub fn at(root: String) -> Self {
        let checkout = repo::checkouts::selected_checkout(&root);
        let branch = checkout
            .as_deref()
            .and_then(|p| repo::git_tools::git_info(std::path::Path::new(p)))
            .and_then(|i| i.branch);
        Self {
            checkout,
            base: repo::default_branch(&root),
            branch,
            root: repo::checkouts::canonical_root(&root),
        }
    }
    pub fn root(&self) -> &str {
        &self.root
    }
}

/// A provider's lane/graph pipeline, optionally attached to a local settlement.
pub(super) struct Factory {
    pub binding: FactoryBinding,
    pub town: Option<Town>,
}

pub(super) enum Target {
    Town(Town),
    Factory(Factory),
}
impl Target {
    pub fn town(&self) -> Option<&Town> {
        match self {
            Self::Town(town) => Some(town),
            Self::Factory(factory) => factory.town.as_ref(),
        }
    }
    pub fn factory(&self) -> Option<&Factory> {
        match self {
            Self::Town(_) => None,
            Self::Factory(factory) => Some(factory),
        }
    }
}
