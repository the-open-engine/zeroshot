//! Registration-owned snapshots. Atomically install the complete set before exposing any field.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use openengine_cluster_protocol::{
    CapturedMember, CapturedTree, FieldName, FileAddress, FileEntryKind, FilePath, FileScope,
    PublicationKey, PublicationManifest, PublicationRead, PublishedFile, PublishedFiles,
    RegisteredArtifactStorage, RunId, PUBLICATION_CHUNK, PUBLICATION_MANIFEST_LIMIT,
};
use openengine_cluster_server::identity::ConnectionIdentity;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use super::{
    FilePublicationOwner, Result, invalid, paths,
    publication::{FilePublication, ManagedPublicationStore},
    transfer,
};

pub fn artifact_storage() -> Option<RegisteredArtifactStorage> {
    match std::env::var("ZEROSHOT_RUNNER_ARTIFACT_STORAGE").as_deref() {
        Ok("platform") => Some(RegisteredArtifactStorage::Platform),
        Ok("runner") | Err(std::env::VarError::NotPresent) => {
            Some(RegisteredArtifactStorage::Runner)
        }
        _ => None,
    }
}

fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

fn owner(request: &FilePublication) -> PublicationKey {
    PublicationKey {
        producer: request.owner.run_id().clone(),
        request: match &request.owner {
            FilePublicationOwner::Request { request, .. } => Some(request.clone()),
            FilePublicationOwner::Final { .. } => None,
        },
    }
}

fn receipt(key: &PublicationKey, names: &BTreeMap<FieldName, String>) -> Result<PublishedFiles> {
    let prefix = match &key.request {
        Some(id) => {
            let id = Sha256::digest(format!("request:{}:request", id.as_str()).as_bytes());
            format!("requests/{id:x}")
        }
        None => "final".into(),
    };
    let mut fields = std::collections::BTreeSet::new();
    names
        .iter()
        .map(|(field, name)| {
            if !fields.insert(field.as_str().to_ascii_lowercase()) || name.contains('/') {
                return Err(invalid("ambiguous artifact name"));
            }
            let address = FileAddress {
                scope: FileScope::Run {
                    run_id: key.producer.clone(),
                },
                path: FilePath::new(format!("{prefix}/{}/{name}", field.as_str()))
                    .map_err(invalid)?,
            };
            Ok((
                field.clone(),
                PublishedFile::Managed {
                    target: "platform".into(),
                    address,
                },
            ))
        })
        .collect()
}

fn member_chunks(input: &mut File, mut length: u64) -> Result<Vec<String>> {
    let mut buffer = vec![0; length.min(PUBLICATION_CHUNK as u64) as usize];
    let mut chunks = Vec::new();
    while length > 0 {
        let size = length.min(PUBLICATION_CHUNK as u64) as usize;
        input.read_exact(&mut buffer[..size])?;
        chunks.push(format!("{:x}", Sha256::digest(&buffer[..size])));
        length -= size as u64;
    }
    Ok(chunks)
}

pub(crate) fn index(name: String, mut input: File) -> Result<CapturedTree> {
    input.rewind()?;
    let index = transfer::copy_validated(&mut input, &mut io::sink(), &mut |_| Ok(()))?;
    let mut entries = Vec::with_capacity(index.len());
    for item in index {
        let offset = item.input_offset;
        let (digest, chunks) = match item.entry.kind {
            FileEntryKind::File { byte_length } => {
                input.seek(SeekFrom::Start(offset))?;
                let chunks = member_chunks(&mut input, byte_length.get())?;
                let mut digest = [0; 32];
                input.read_exact(&mut digest)?;
                (
                    Some(digest.iter().map(|b| format!("{b:02x}")).collect()),
                    chunks,
                )
            }
            FileEntryKind::Directory => (None, Vec::new()),
        };
        entries.push(CapturedMember {
            entry: item.entry,
            offset,
            digest,
            chunks,
        });
    }
    input.rewind()?;
    let mut hasher = Sha256::new();
    let size = io::copy(&mut input, &mut hasher)?;
    Ok(CapturedTree {
        name,
        size,
        digest: format!("{:x}", hasher.finalize()),
        entries,
    })
}

#[derive(Clone)]
pub struct CaptureStore(PathBuf);

#[derive(Serialize, Deserialize)]
struct Record {
    manifest: PublicationManifest,
    paths_digest: String,
}

pub(crate) fn destination(directory: &Path, field: &FieldName) -> Result<PathBuf> {
    Ok(directory.join(hash(field)?))
}

impl CaptureStore {
    pub fn new(storage: &Path) -> Self {
        Self(storage.join("run-publications"))
    }

    fn parent(&self, producer: &RunId) -> Result<PathBuf> {
        Ok(self.0.join(hash(producer)?))
    }

    pub(crate) fn path(&self, key: &PublicationKey) -> Result<PathBuf> {
        Ok(self.parent(&key.producer)?.join(hash(key)?))
    }

    fn read_record(path: &Path) -> Result<Record> {
        let mut buffer = Vec::new();
        paths::open_source(&path.join("manifest"))?
            .take(PUBLICATION_MANIFEST_LIMIT as u64 + 1)
            .read_to_end(&mut buffer)?;
        if buffer.len() > PUBLICATION_MANIFEST_LIMIT {
            return Err(invalid("oversized publication"));
        }
        Ok(serde_json::from_slice(&buffer)?)
    }

    fn record(&self, key: &PublicationKey) -> Result<Record> {
        let record = Self::read_record(&self.path(key)?)?;
        if &record.manifest.key != key {
            return Err(invalid("incorrect publication owner"));
        }
        Ok(record)
    }

    pub(crate) fn staging(&self, key: &PublicationKey) -> Result<tempfile::TempDir> {
        paths::private_root(&self.0)?;
        let parent = self.parent(&key.producer)?;
        paths::private_root(&parent)?;
        tempfile::Builder::new()
            .prefix(".stage-")
            .tempdir_in(parent)
    }

    pub(crate) fn install(
        &self,
        stage: tempfile::TempDir,
        manifest: PublicationManifest,
        paths_digest: String,
    ) -> Result<()> {
        let dest = self.path(&manifest.key)?;
        let bytes = serde_json::to_vec(&Record {
            manifest,
            paths_digest,
        })?;
        if bytes.len() > PUBLICATION_MANIFEST_LIMIT {
            return Err(invalid("oversized publication"));
        }
        let mut file = File::create_new(stage.path().join("manifest"))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        File::open(stage.path())?.sync_all()?;
        fs::rename(stage.path(), &dest)?;
        #[cfg(unix)]
        File::open(dest.parent().expect("has parent"))?.sync_all()?;
        Ok(())
    }

    #[cfg(feature = "kubernetes")]
    pub(crate) fn pending(&self, producer: &RunId) -> Result<Vec<PublicationKey>> {
        let parent = self.parent(producer)?;
        if !parent.try_exists()? {
            return Ok(Vec::new());
        }
        let mut keys = vec![];
        for dir in fs::read_dir(parent)? {
            let dir = dir?;
            if dir.file_name().to_string_lossy().starts_with(".stage-") {
                continue;
            }
            let key = Self::read_record(&dir.path())?.manifest.key;
            if key.producer != *producer || self.path(&key)? != dir.path() {
                return Err(invalid("incorrect publication owner"));
            }
            keys.push(key);
        }
        Ok(keys)
    }

    pub fn respond(&self, command: PublicationRead) -> Result<Vec<u8>> {
        match command {
            PublicationRead::Manifest { key } => {
                Ok(serde_json::to_vec(&self.record(&key)?.manifest)?)
            }
            PublicationRead::Read {
                key,
                field,
                offset,
                length,
            } => {
                if length == 0 || length as usize > PUBLICATION_CHUNK {
                    return Err(invalid("invalid publication chunk"));
                }
                let mut file = paths::open_source(&destination(&self.path(&key)?, &field)?)?;
                let total = file.metadata()?.len();
                if offset
                    .checked_add(u64::from(length))
                    .is_none_or(|end| end > total)
                {
                    return Err(invalid("invalid publication offset"));
                }
                file.seek(SeekFrom::Start(offset))?;
                let mut buffer = vec![0; length as usize];
                file.read_exact(&mut buffer)?;
                Ok(buffer)
            }
            PublicationRead::Imported { key, digest } => {
                let record = self.record(&key)?;
                if artifact_storage() != Some(RegisteredArtifactStorage::Platform)
                    || hash(&record.manifest)? != digest
                {
                    return Err(super::denied());
                }
                for field in record.manifest.fields.keys() {
                    match fs::remove_file(destination(&self.path(&key)?, field)?) {
                        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                        result => result?,
                    }
                }
                Ok(Vec::new())
            }
        }
    }
}

impl ManagedPublicationStore for CaptureStore {
    fn capture(
        &self,
        identity: &ConnectionIdentity,
        workspace: &Path,
        request: &FilePublication,
    ) -> Result<PublishedFiles> {
        if let Some(files) = self.committed_receipt(identity, request)? {
            return Ok(files);
        }
        let key = owner(request);
        let mut names = BTreeMap::new();
        let mut sources = BTreeMap::new();
        for (field, path) in &request.paths {
            let requested = workspace.join(path);
            if requested
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            {
                return Err(super::denied());
            }
            paths::reject_links(&requested)?;
            let source = super::filepath_source(workspace, &request.inputs, path)?;
            let name = Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace");
            names.insert(field.clone(), name.to_owned());
            sources.insert(field, source);
        }
        let files = receipt(&key, &names)?;
        (request.preflight)(&files)?;
        let stage = self.staging(&key)?;
        let mut fields = BTreeMap::new();
        for (field, source) in sources {
            if request.cancellation.is_cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let mut file = File::create_new(destination(stage.path(), field)?)?;
            super::pack(&source, &mut file)?;
            file.sync_all()?;
            fields.insert(field.clone(), index(names[field].clone(), file)?);
        }
        if request.cancellation.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.install(
            stage,
            PublicationManifest { key, fields },
            hash(&request.paths)?,
        )?;
        Ok(files)
    }

    fn committed_receipt(
        &self,
        _identity: &ConnectionIdentity,
        request: &FilePublication,
    ) -> Result<Option<PublishedFiles>> {
        let key = owner(request);
        if !self.path(&key)?.try_exists()? {
            return Ok(None);
        }
        let record = self.record(&key)?;
        if hash(&request.paths)? != record.paths_digest {
            return Err(invalid("conflicting artifact publication"));
        }
        let names = record
            .manifest
            .fields
            .into_iter()
            .map(|(field, tree)| (field, tree.name))
            .collect();
        let files = receipt(&key, &names)?;
        (request.preflight)(&files)?;
        Ok(Some(files))
    }
}
