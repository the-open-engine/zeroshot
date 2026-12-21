//! Run-scoped reservations survive workspace rollback. A response confirms only the reserved effect.
use std::path::{Path, PathBuf};
use std::io::{Read, Write};
use async_trait::async_trait;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use crate::execution::platform::{self, FileAccess};

/// Older versions recorded confirmed issue URLs as JSON strings. Keep them readable in place.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub enum IssuePublication {
    Confirmed(String),
    Attempted {
        operation: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
    },
    Comment(Box<crate::native_v2_comment_delivery::PublicationRecord>),
}
impl IssuePublication {
    /// Validate a publication before accepting it from persistent storage or a target.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            // Hosted stores supported 8192-byte issue URLs before reservations were introduced.
            // Without controls, JSON can at most double the suffix, keeping it below 16 KiB.
            Self::Confirmed(url)
                if url.len() <= 8192
                    && url.starts_with("https://")
                    && !url.chars().any(char::is_control) =>
            {
                Ok(())
            }
            Self::Attempted { operation, author }
                if author.as_ref().is_none_or(|id| {
                    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
                }) && uuid::Uuid::parse_str(operation)
                    .is_ok_and(|id| !id.is_nil() && id.to_string() == *operation) =>
            {
                Ok(())
            }
            Self::Comment(record) => record.validate().map_err(|e| e.to_string()),
            _ => Err("invalid issue publication record".into()),
        }
    }
}
#[async_trait]
pub trait IssuePublicationStore: Send + Sync {
    async fn load(&self, key: &str) -> Result<Option<IssuePublication>, String>;
    /// Atomically replace the expected record. `None` releases a definitively refused request.
    async fn compare_and_set(
        &self,
        key: &str,
        expected: Option<&IssuePublication>,
        next: Option<&IssuePublication>,
    ) -> Result<(), String>;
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
fn read(path: &Path) -> Result<Option<IssuePublication>, String> {
    let file = match platform::private_file(path, FileAccess::Read) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(16 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 16 * 1024 {
        return Err("oversized issue publication record".into());
    }
    let record: IssuePublication =
        serde_json::from_slice(&bytes).map_err(|_| "invalid issue publication record")?;
    record.validate()?;
    Ok(Some(record))
}
fn write(path: &Path, record: &IssuePublication) -> Result<(), std::io::Error> {
    let root = path.parent().expect("issue record has parent");
    let tmp = root.join(format!(".{}.tmp", uuid::Uuid::now_v7()));
    let result = (|| {
        let mut f = platform::private_file(&tmp, FileAccess::CreateNew)?;
        f.write_all(&serde_json::to_vec(record)?)?;
        f.sync_all()?;
        drop(f);
        platform::commit_file(&tmp, path, root)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}
fn remove(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)?;
    #[cfg(unix)]
    std::fs::File::open(path.parent().expect("issue record has parent"))?.sync_all()?;
    Ok(())
}
#[async_trait]
impl IssuePublicationStore for LocalIssuePublicationStore {
    async fn load(&self, key: &str) -> Result<Option<IssuePublication>, String> {
        let path = self.path(key)?;
        tokio::task::spawn_blocking(move || read(&path))
            .await
            .map_err(|_| "issue storage task failed")?
    }
    async fn compare_and_set(
        &self,
        key: &str,
        expected: Option<&IssuePublication>,
        next: Option<&IssuePublication>,
    ) -> Result<(), String> {
        if let Some(record) = next {
            record.validate()?;
        }
        let path = self.path(key)?;
        let root = self.root.clone();
        let expected = expected.cloned();
        let next = next.cloned();
        tokio::task::spawn_blocking(move || {
            platform::private_directory(&root).map_err(|e| e.to_string())?;
            let lock = platform::private_file(&path.with_extension("lock"), FileAccess::ReadWrite)
                .map_err(|e| e.to_string())?;
            lock.lock_exclusive().map_err(|e| e.to_string())?;
            if read(&path)? != expected {
                return Err("issue publication changed concurrently".into());
            }
            match next {
                Some(record) => write(&path, &record),
                None if expected.is_some() => remove(&path),
                None => Ok(()),
            }
            .map_err(|e| e.to_string())
        })
        .await
        .map_err(|_| "issue storage task failed")?
    }
}
