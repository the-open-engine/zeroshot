//! Immutable publication reads on the authenticated reverse listener.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use crate::{FieldName, FileEntry, IdempotencyKey, RunId};

pub const REGISTERED_PUBLICATION_PATH: &str = "/native-v2/registered-publications/v1";
pub const PUBLICATION_CHUNK: usize = 1024 * 1024;
pub const PUBLICATION_MANIFEST_LIMIT: usize = 24 * 1024 * 1024;

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationKey {
    pub producer: RunId,
    pub request: Option<IdempotencyKey>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapturedMember {
    pub entry: FileEntry,
    pub offset: u64,
    pub digest: Option<String>,
    pub chunks: Vec<String>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapturedTree {
    pub name: String,
    pub size: u64,
    pub digest: String,
    pub entries: Vec<CapturedMember>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationManifest {
    pub key: PublicationKey,
    pub fields: BTreeMap<FieldName, CapturedTree>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum PublicationRead {
    Manifest {
        key: PublicationKey,
    },
    Read {
        key: PublicationKey,
        field: FieldName,
        offset: u64,
        length: u32,
    },
    /// A completed upstream import can release the private staging bytes.
    Imported {
        key: PublicationKey,
        digest: String,
    },
}

impl CapturedTree {
    /// Validate the complete canonical transfer index before accepting any locator.
    /// This requires no file bytes and therefore works for remote custody.
    pub fn valid_index(&self) -> bool {
        use crate::{
            FileEntryKind, FilePath, MAX_FILE_ENTRIES, MAX_FILE_HEADER_BYTES,
            MAX_FILE_METADATA_BYTES, MAX_FILE_TRANSFER_BYTES,
        };
        let digest = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        };
        if self.name.is_empty()
            || self.name.contains('/')
            || FilePath::new(self.name.clone()).is_err()
            || self.entries.is_empty()
            || self.entries.len() > MAX_FILE_ENTRIES
            || self.size > MAX_FILE_TRANSFER_BYTES
            || !digest(&self.digest)
        {
            return false;
        }
        let mut metadata = 0;
        let mut offset = 8u64;
        let mut parents = std::collections::BTreeSet::new();
        let mut unique = std::collections::BTreeSet::new();
        for (i, member) in self.entries.iter().enumerate() {
            let path = member.entry.path.as_str();
            if (i == 0) != path.is_empty()
                || !unique.insert(path.to_ascii_lowercase())
                || (i > 0 && !parents.contains(path.rsplit_once('/').map_or("", |(p, _)| p)))
            {
                return false;
            }
            let Ok(header) = serde_json::to_vec(&member.entry) else {
                return false;
            };
            metadata += header.len();
            offset += 4 + header.len() as u64;
            if member.offset != offset
                || header.len() > MAX_FILE_HEADER_BYTES
                || metadata > MAX_FILE_METADATA_BYTES
            {
                return false;
            }
            match member.entry.kind {
                FileEntryKind::Directory => {
                    if member.digest.is_some() || !member.chunks.is_empty() {
                        return false;
                    }
                    parents.insert(path);
                }
                FileEntryKind::File { byte_length } => {
                    let length = byte_length.get();
                    if length > MAX_FILE_TRANSFER_BYTES
                        || !member.digest.as_deref().is_some_and(digest)
                        || member.chunks.len() as u64 != length.div_ceil(PUBLICATION_CHUNK as u64)
                        || !member.chunks.iter().all(|s| digest(s))
                    {
                        return false;
                    }
                    offset += length + 32;
                }
            }
            if offset > MAX_FILE_TRANSFER_BYTES {
                return false;
            }
        }
        offset + 4 == self.size
    }
}
