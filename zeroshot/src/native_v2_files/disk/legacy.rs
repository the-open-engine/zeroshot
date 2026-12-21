//! Verified original identities for retained pre-v5 publication receipts. The old exact address
//! remains redeemable; enumeration and newly emitted references use only the public admission.
use super::*;
use openengine_cluster_protocol::RunId;

impl DiskFileStore {
    pub(super) fn bind_public_run_in(&self, root: &RunId, owners: &[RunId]) -> Result<()> {
        if !owners.contains(root) {
            return Err(denied());
        }
        let (_lock, mut catalog) = self.load()?;
        for owner in owners {
            if catalog
                .public_runs
                .get(owner)
                .is_some_and(|known| known != root)
            {
                return Err(denied());
            }
        }
        for owner in owners {
            catalog.public_runs.insert(owner.clone(), root.clone());
        }
        self.save(&catalog)
    }
}

pub(super) fn public_address(catalog: &Catalog, tree: &Tree) -> Option<FileAddress> {
    if !matches!(tree.address.scope, FileScope::Run { .. }) {
        return Some(tree.address.clone());
    }
    if tree.address.path.as_str().starts_with("publications/") {
        return Some(tree.address.clone());
    }
    let owner = tree.owner.as_ref()?;
    let root = catalog.public_runs.get(owner.run_id())?;
    Some(super::super::publication::canonical_address(
        root,
        &tree.address,
    ))
}

fn matches_public_address(catalog: &Catalog, tree: &Tree, requested: &FileAddress) -> bool {
    let Some(public) = public_address(catalog, tree) else {
        return false;
    };
    if public == *requested {
        return true;
    }
    // Earlier reissued receipts ended at the digest. Accept that exact address for the
    // same retained tree and run, through the same member and owner checks below.
    public != tree.address
        && public.scope == requested.scope
        && public
            .path
            .as_str()
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            == Some(requested.path.as_str())
}

pub(super) fn tree<'a>(
    store: &DiskFileStore,
    catalog: &'a Catalog,
    partition: &str,
    request: FileAuthorization<'_>,
) -> Result<&'a Tree> {
    let FileAuthorization {
        access,
        selection,
        action,
    } = request;
    let address = &selection.address;
    // Full, exact legacy receipts remain a constrained file-only redemption path.
    let tree = if let Some(tree) = catalog.trees.get(&key(&(partition, address))?) {
        tree
    } else {
        catalog
            .trees
            .values()
            .find(|tree| {
                matches_public_address(catalog, tree, address)
                    && store
                        .member_authority(
                            access,
                            &FileSelection {
                                address: tree.address.clone(),
                                member: selection.member.clone(),
                            },
                            action,
                        )
                        .is_ok_and(|partition| partition == tree.partition)
            })
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "file publication unavailable")
            })?
    };
    let private_selection = FileSelection {
        address: tree.address.clone(),
        member: selection.member.clone(),
    };
    store.authorize_owner(
        FileAuthorization {
            access,
            selection: &private_selection,
            action,
        },
        tree.owner.as_ref(),
    )?;
    Ok(tree)
}

impl DiskFileStore {
    /// Recheck both the public receipt and its retained producer's member authority.
    pub(super) fn check_publication_entry(
        &self,
        request: FileAuthorization<'_>,
        tree: &Tree,
        entry: &FileEntry,
    ) -> Result<()> {
        let partition = self.member_authority(request.access, request.selection, request.action)?;
        self.check_entry(
            FileAuthorization {
                access: request.access,
                selection: request.selection,
                action: request.action,
            },
            &partition,
            entry,
        )?;
        if request.selection.address != tree.address {
            let selected = FileSelection {
                address: tree.address.clone(),
                member: entry.path.clone(),
            };
            if self.member_authority(request.access, &selected, request.action)? != tree.partition {
                return Err(denied());
            }
            self.authorize_owner(
                FileAuthorization {
                    access: request.access,
                    selection: &selected,
                    action: request.action,
                },
                tree.owner.as_ref(),
            )?;
        }
        Ok(())
    }
}
