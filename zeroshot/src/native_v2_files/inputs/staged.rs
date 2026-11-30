//! Host-private checkpoint bindings for staged selectors retained by a hosting adapter.
use super::*;

/// The host retains the authorized staged sources through restoration. The map keys are the
/// original JSON pointers used to derive mutable filenames. Store this alongside a private snapshot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StagedInputBinding {
    pub run_id: RunId,
    pub key: IdempotencyKey,
    pub sources: BTreeMap<String, FilePin>,
}

impl WorkspaceFiles {
    /// Export one owner's active bindings, omitting keys the host restores independently.
    /// Only the remaining keys require staged sources and pin verification.
    pub fn staged_input_bindings(
        &self,
        owner: &RunId,
        excluded: &std::collections::BTreeSet<IdempotencyKey>,
    ) -> io::Result<Vec<StagedInputBinding>> {
        let (directory, _lock) = self.lock_input_directory()?;
        let mut bindings = Vec::new();
        for name in directory.entries()? {
            let Some(manifest) = active_manifest(&directory, &name?, owner)? else {
                continue;
            };
            if !excluded.contains(&manifest.key) {
                bindings.push(self.staged_binding(manifest)?);
            }
        }
        bindings.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(bindings)
    }

    fn staged_binding(&self, manifest: Manifest) -> io::Result<StagedInputBinding> {
        let mut sources = BTreeMap::new();
        for (pointer, source) in &manifest.sources {
            let Source::Staged { pin: selector } = source else {
                return Err(invalid("file input binding contains a non-staged source"));
            };
            // A controller can lose its process after recording the manifest but before it
            // finishes pinning. A private snapshot must not publish that incomplete admission.
            if !self
                .host
                .pin_exists(&self.input_access(), &pin(&manifest, pointer)?)?
            {
                return Err(invalid("file input binding has incomplete pins"));
            }
            sources.insert(pointer.clone(), selector.clone());
        }
        Ok(StagedInputBinding {
            run_id: manifest.run_id,
            key: manifest.key,
            sources,
        })
    }

    /// Restore one trusted snapshot binding into the new capsule's private manifest directory.
    /// Each capsule owns its pins. A retry completes missing pins using the existing nonce.
    /// Materialize the owner's inputs after importing its bindings and before applying saved edits.
    pub fn restore_staged_input_binding(
        &self,
        owner: &RunId,
        binding: &StagedInputBinding,
    ) -> io::Result<PathBuf> {
        if binding.sources.is_empty() {
            return Err(invalid("file input binding is empty"));
        }
        let sources = binding
            .sources
            .iter()
            .map(|(pointer, pin)| (pointer.clone(), Source::Staged { pin: pin.clone() }))
            .collect();
        let (directory, _lock) = self.lock_input_directory()?;
        let expected = Manifest::new(&binding.run_id, owner, &binding.key, sources);
        let (manifest, _) = bind_file_inputs(&directory, expected, true)?;
        self.pin_file_inputs(&manifest)?;
        self.input_root(owner, &binding.key)
    }
}
