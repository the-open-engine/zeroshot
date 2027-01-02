//! Promote the worker's immutable capture before exposing its corresponding ledger page.
//! The worker's copy remains authoritative for retries until promotion is durable.
use super::*;
use crate::native_v2_files::{
    FileAccess, FileReplaceRequest, WorkspaceFiles,
    captures::{self, CaptureStore},
    registered::staging_run,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

impl Coordinator {
    pub(super) async fn copy_publications(
        &self,
        w: &Work,
        keys: Vec<PublicationKey>,
    ) -> Result<(), Error> {
        let store = CaptureStore::new(&self.storage);
        for key in keys {
            if key.producer != w.id {
                return Err(Error::invalid("publication owner mismatch"));
            }
            if store
                .path(&key)
                .map_err(|_| unavailable())?
                .try_exists()
                .map_err(|_| unavailable())?
            {
                continue;
            }
            let read = PublicationRead::Manifest { key: key.clone() };
            let Reply::Manifest(manifest) = self.call(w, &Command::Publication(read), 15).await?
            else {
                return Err(unavailable());
            };
            if manifest.key != key || !manifest.fields.values().all(CapturedTree::valid_index) {
                return Err(Error::invalid("invalid publication index"));
            }
            let stage = store.staging(&key).map_err(|_| unavailable())?;
            for (field, tree) in &manifest.fields {
                let path = captures::destination(stage.path(), field).map_err(|_| unavailable())?;
                let mut file = tokio::fs::File::options()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .await
                    .map_err(|_| unavailable())?;
                let mut offset = 0;
                while offset < tree.size {
                    let length = (tree.size - offset).min(PUBLICATION_CHUNK as u64) as u32;
                    let read = PublicationRead::Read {
                        key: key.clone(),
                        field: field.clone(),
                        offset,
                        length,
                    };
                    let Reply::Chunk(bytes) = self.call(w, &Command::Publication(read), 30).await?
                    else {
                        return Err(unavailable());
                    };
                    if bytes.len() != length as usize {
                        return Err(unavailable());
                    }
                    file.write_all(&bytes).await.map_err(|_| unavailable())?;
                    offset += u64::from(length);
                }
                file.sync_all().await.map_err(|_| unavailable())?;
                let file = file.into_std().await;
                let name = tree.name.clone();
                let received = tokio::task::spawn_blocking(move || captures::index(name, file))
                    .await
                    .map_err(|_| unavailable())?
                    .map_err(|_| unavailable())?;
                if &received != tree {
                    return Err(Error::invalid("worker capture changed"));
                }
            }
            // Coordinator copies never act as the executing worker's publication store.
            store
                .install(stage, manifest, String::new())
                .map_err(|_| unavailable())?;
        }
        Ok(())
    }

    // Upstream re-stages accepted pins with a new upload operation before every
    // delivery, including retries. Decision replay is checked by the worker.
    pub(super) async fn stage_answer_files(
        &self,
        w: &Work,
        command: &Command,
    ) -> Result<Vec<FileAddress>, Error> {
        let decisions = match command {
            Command::Decide { decisions, .. }
            | Command::Resume {
                decisions: Some(decisions),
                ..
            } => decisions,
            _ => return Ok(Vec::new()),
        };
        let mut selections = Vec::new();
        for decision in decisions {
            if let Some(RequestResolution::Answer { answer, .. }) = &decision.resolution {
                collect(&answer.output, &w.id, decision.sequence, &mut selections);
            }
        }
        for selection in &selections {
            let path = self.storage.clone();
            let source = selection.clone();
            let spool = tokio::task::spawn_blocking(move || {
                let files = mount(&path)?;
                let mut spool = tempfile::tempfile()?;
                files.host.download(&access(&files), &source, &mut spool)?;
                std::io::Seek::rewind(&mut spool)?;
                Ok::<_, io::Error>(spool)
            })
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
            let total = spool.metadata().map_err(|_| unavailable())?.len();
            let mut spool = tokio::fs::File::from_std(spool);
            let mut offset = 0;
            let id = worker::random().map_err(|_| unavailable())?;
            while offset < total {
                let size = (total - offset).min(PUBLICATION_CHUNK as u64) as usize;
                let mut bytes = vec![0; size];
                spool
                    .read_exact(&mut bytes)
                    .await
                    .map_err(|_| unavailable())?;
                let upload = Stage {
                    selection: selection.clone(),
                    id,
                    bytes,
                    offset,
                    total,
                };
                if !matches!(
                    self.worker_call(w, &Command::Stage(upload), 30).await?,
                    Reply::Accepted
                ) {
                    return Err(unavailable());
                }
                offset += size as u64;
            }
        }
        Ok(selections.into_iter().map(|item| item.address).collect())
    }

    pub(super) async fn release_answer_copies(&self, addresses: Vec<FileAddress>) {
        if addresses.is_empty() {
            return;
        }
        let root = self.storage.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(files) = mount(&root) {
                crate::native_v2_files::registered::release_answers(&files, addresses);
            }
        })
        .await;
    }
}

fn collect(value: &serde_json::Value, run: &RunId, sequence: u64, out: &mut Vec<FileSelection>) {
    match value {
        serde_json::Value::Object(fields) => {
            if fields.get("kind").and_then(|v| v.as_str()) == Some("target")
                && let Ok(RunFileInput::Target { selection }) =
                    serde_json::from_value(value.clone())
                && crate::native_v2_files::registered::answer_selection(&selection, run, sequence)
            {
                out.push(selection);
            } else {
                for v in fields.values() {
                    collect(v, run, sequence, out);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for v in items {
                collect(v, run, sequence, out);
            }
        }
        _ => (),
    }
}

fn mount(storage: &Path) -> io::Result<WorkspaceFiles> {
    let (host, identity, _) = crate::native_v2_cli::files::local_file_store_at(storage)
        .map_err(|_| io::Error::other("cannot open staged answer"))?;
    Ok(WorkspaceFiles {
        target: host.target().to_owned(),
        host: Arc::new(host.with_runner_staging()),
        identity,
        directory: storage.join("workspace-inputs"),
    })
}

fn access(files: &WorkspaceFiles) -> FileAccess<'_> {
    FileAccess {
        target: &files.target,
        identity: &files.identity,
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Stage {
    selection: FileSelection,
    id: [u8; 32],
    bytes: Vec<u8>,
    offset: u64,
    total: u64,
}

impl Stage {
    pub(super) fn accept(self, storage: &Path) -> Result<Reply, String> {
        self.write(storage)
            .map_err(|_| "cannot stage answer file".to_owned())
    }
    fn write(self, storage: &Path) -> io::Result<Reply> {
        use std::io::Seek;
        let address = self.selection.address;
        if staging_run(&address).is_none()
            || !self.selection.member.as_str().is_empty()
            || self.total > MAX_FILE_TRANSFER_BYTES
            || self.bytes.is_empty()
            || self.bytes.len() > PUBLICATION_CHUNK
            || self
                .offset
                .checked_add(self.bytes.len() as u64)
                .is_none_or(|e| e > self.total)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let id: String = self.id.iter().map(|b| format!("{b:02x}")).collect();
        let path = storage.join(format!(".stage-{id}"));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(self.offset == 0)
            .open(&path)?;
        if file.seek(io::SeekFrom::End(0))? != self.offset {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.write_all(&self.bytes)?;
        if file.stream_position()? == self.total {
            file.rewind()?;
            let files = mount(storage)?;
            let operation = IdempotencyKey::new(id).map_err(io::Error::other)?;
            let result = files.host.replace(
                &access(&files),
                &FileReplaceRequest { address, operation },
                &mut file,
            );
            fs::remove_file(path)?;
            result?;
        }
        Ok(Reply::Accepted)
    }
}

#[test]
fn registered_file_answer_can_be_staged_again_after_release() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("feedback");
    fs::write(&input, b"approved").unwrap();
    let mut bytes = Vec::new();
    crate::native_v2_files::pack(&input, &mut bytes).unwrap();
    let selection = FileSelection {
        address: FileAddress {
            scope: FileScope::Org,
            path: FilePath::new(format!(
                ".zeroshot-staging/{}/1/accepted-{}",
                uuid::Uuid::now_v7(),
                "a".repeat(64)
            ))
            .unwrap(),
        },
        member: FilePath::new("").unwrap(),
    };
    for id in [[1; 32], [2; 32]] {
        let upload = Stage {
            selection: selection.clone(),
            id,
            bytes: bytes.clone(),
            offset: 0,
            total: bytes.len() as u64,
        };
        assert!(matches!(
            upload.accept(root.path()).unwrap(),
            Reply::Accepted
        ));
        let files = mount(root.path()).unwrap();
        let mut read = Vec::new();
        files
            .host
            .download(&access(&files), &selection, &mut read)
            .unwrap();
        assert_eq!(read, bytes);
        crate::native_v2_files::registered::release_answers(
            &files,
            vec![selection.address.clone()],
        );
        assert!(
            files
                .host
                .download(&access(&files), &selection, &mut io::sink())
                .is_err()
        );
    }
}
