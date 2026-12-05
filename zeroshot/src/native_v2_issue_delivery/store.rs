//! Confirmed effects only: a lost acknowledgement deliberately permits a resend.
use std::path::PathBuf;
use std::io::{Read, Write};
use async_trait::async_trait;
use crate::execution::platform::{self, FileAccess};

#[async_trait]
pub trait IssuePublicationStore: Send + Sync {
    async fn lookup(&self, key: &str) -> Result<Option<String>, String>;
    /// Persist before acknowledging. Records live outside workspace/checkpoint rollback.
    async fn record(&self, key: &str, issue_url: &str) -> Result<(), String>;
}

pub struct LocalIssuePublicationStore {
    root: PathBuf,
}
impl LocalIssuePublicationStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
    fn path(&self, key: &str) -> Result<PathBuf, String> {
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid issue publication key".into());
        }
        Ok(self.root.join(format!("{key}.json")))
    }
}
#[async_trait]
impl IssuePublicationStore for LocalIssuePublicationStore {
    async fn lookup(&self, key: &str) -> Result<Option<String>, String> {
        let path = self.path(key)?;
        tokio::task::spawn_blocking(move || {
            let mut file = match platform::private_file(&path, FileAccess::Read) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.to_string()),
            };
            let mut bytes = String::new();
            file.read_to_string(&mut bytes).map_err(|e| e.to_string())?;
            serde_json::from_str(&bytes)
                .map(Some)
                .map_err(|_| "invalid issue publication record".into())
        })
        .await
        .map_err(|_| "issue storage task failed".to_owned())?
    }
    async fn record(&self, key: &str, issue_url: &str) -> Result<(), String> {
        let path = self.path(key)?;
        let root = self.root.clone();
        let value = issue_url.to_owned();
        tokio::task::spawn_blocking(move || {
            platform::private_directory(&root).map_err(|e| e.to_string())?;
            let temporary = root.join(format!(".{}.tmp", uuid::Uuid::now_v7()));
            let result = (|| {
                let mut file = platform::private_file(&temporary, FileAccess::CreateNew)?;
                file.write_all(&serde_json::to_vec(&value)?)?;
                file.sync_all()?;
                drop(file);
                platform::commit_file(&temporary, &path, &root)
            })();
            if result.is_err() {
                let _ = std::fs::remove_file(temporary);
            }
            result.map_err(|e: std::io::Error| e.to_string())
        })
        .await
        .map_err(|_| "issue storage task failed".to_owned())?
    }
}
