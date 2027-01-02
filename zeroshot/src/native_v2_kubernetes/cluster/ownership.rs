//! Record intent before issuing a create. A name is a discovery key, never
//! sufficient authority to adopt or delete an object. Keep the launch token
//! across uncertain API replies and pin the first observed UID permanently.
use std::{fs, io::Write, path::PathBuf};

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::{Cluster, Result, api::ApiFailure};

const TOKEN: &str = "zeroshot.sh/launch-id";
const DIGEST: &str = "zeroshot.sh/spec-hash";
const STORAGE_ERROR: &str = "cannot access Kubernetes ownership record";
const FOREIGN: &str = "Kubernetes object ownership conflict";

#[derive(Serialize, Deserialize)]
pub(super) struct Binding {
    token: String,
    digest: String,
    uid: Option<String>,
    #[serde(default)]
    pub(super) missing_since_ms: Option<u64>,
    namespace: String,
    // The worker manifest has only a Secret reference. Never store Secret data.
    pub(super) manifest: Option<Value>,
    pub(super) released: bool,
    pub(super) terminated: bool,
}

impl Binding {
    fn new(namespace: &str, object: &Value) -> Self {
        let manifest = (object["kind"] == "Pod").then(|| object.clone());
        let public = if object["kind"] == "Secret" {
            &object["metadata"]
        } else {
            object
        };
        let digest = Sha256::digest(public.to_string());
        Self {
            token: uuid::Uuid::now_v7().to_string(),
            digest: format!("{digest:x}"),
            uid: None,
            missing_since_ms: None,
            namespace: namespace.into(),
            manifest,
            released: false,
            terminated: false,
        }
    }
}

pub(super) fn uid(value: &Value) -> Result<&str> {
    value["metadata"]["uid"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "Kubernetes UID unavailable".into())
}

pub(super) struct Object<'a> {
    cluster: &'a Cluster,
    kind: &'static str,
    pub(super) name: String,
    pub(super) path: String,
    file: PathBuf,
}

impl Cluster {
    pub(super) fn object(&self, kind: &'static str, id: &str) -> Result<Object<'_>> {
        let id = uuid::Uuid::parse_str(id).map_err(|_| "invalid Kubernetes run identity")?;
        let prefix = if kind == "persistentvolumeclaims" {
            "data"
        } else {
            "run"
        };
        let name = format!("zs-{prefix}-{}", id.simple());
        Ok(Object {
            cluster: self,
            kind,
            path: format!("{kind}/{name}"),
            file: self.storage.join(format!("{kind}-{name}.json")),
            name,
        })
    }
}

impl Object<'_> {
    pub(super) fn load(&self) -> Result<Option<Binding>> {
        match fs::read(&self.file) {
            Ok(data) => {
                let binding: Binding = serde_json::from_slice(&data).map_err(|_| STORAGE_ERROR)?;
                if binding.namespace != self.cluster.config.namespace {
                    return Err("Kubernetes worker namespace changed with retained state".into());
                }
                Ok(Some(binding))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(STORAGE_ERROR.into()),
        }
    }

    fn persist(&self, binding: &Binding, create: bool) -> std::io::Result<()> {
        let mut file = NamedTempFile::new_in(&self.cluster.storage)?;
        file.write_all(&serde_json::to_vec(binding)?)?;
        file.as_file().sync_all()?;
        if create {
            file.persist_noclobber(&self.file)?;
        } else {
            file.persist(&self.file)?;
        }
        fs::File::open(&self.cluster.storage)?.sync_all()
    }

    pub(super) fn save(&self, binding: &Binding) -> Result<()> {
        self.persist(binding, false)
            .map_err(|_| STORAGE_ERROR.into())
    }

    pub(super) fn forget(&self) -> Result<()> {
        fs::remove_file(&self.file).map_err(|_| STORAGE_ERROR.to_string())
    }

    fn check(&self, binding: &mut Binding, value: &Value) -> Result<()> {
        let meta = &value["metadata"];
        let observed = uid(value)?;
        if meta["name"] != self.name
            || meta["namespace"] != binding.namespace
            || meta["annotations"][TOKEN] != binding.token
            || meta["annotations"][DIGEST] != binding.digest
            || binding.uid.as_deref().is_some_and(|v| v != observed)
        {
            return Err(FOREIGN.into());
        }
        if binding.uid.is_none() {
            binding.uid = Some(observed.to_owned());
            self.save(binding)?;
        }
        Ok(())
    }

    pub(super) async fn get(&self, binding: &mut Binding) -> Result<Option<Value>> {
        let object = self.cluster.api.get(&self.path).await?;
        if let Some(value) = &object {
            self.check(binding, value)?;
        } else if binding.uid.is_none() && !binding.released {
            // A crash can precede the POST, or its reply can race a late create.
            // Keep looking past the API request deadline. No worker can write
            // until we have pinned its UID and persisted the gate release.
            let now = super::super::now();
            if let Some(since) = binding.missing_since_ms {
                if now.saturating_sub(since) >= 120_000 {
                    return Ok(None);
                }
            } else {
                binding.missing_since_ms = Some(now);
                self.save(binding)?;
            }
            return Err(format!(
                "uncertain Kubernetes create for {}, awaiting ownership evidence",
                self.path
            ));
        }
        Ok(object)
    }

    /// Only absence of a previously pinned object proves loss. A missing local
    /// binding, a foreign UID, or an unavailable API leaves ownership uncertain.
    pub(super) async fn pinned_exists(&self) -> Result<bool> {
        let mut binding = self.load()?.filter(|b| b.uid.is_some()).ok_or(FOREIGN)?;
        Ok(self.get(&mut binding).await?.is_some())
    }

    pub(super) async fn require(&self) -> Result<Value> {
        let mut binding = self.load()?.ok_or(FOREIGN)?;
        let value = self
            .get(&mut binding)
            .await?
            .ok_or("retained Kubernetes resource is missing")?;
        if !value["metadata"]["deletionTimestamp"].is_null() {
            return Err("Kubernetes resource is terminating".into());
        }
        Ok(value)
    }

    pub(super) async fn create(&self, mut value: Value) -> Result<(Binding, Value)> {
        value["metadata"]["name"] = json!(self.name);
        value["metadata"]["namespace"] = json!(self.cluster.config.namespace);
        let mut binding = Binding::new(&self.cluster.config.namespace, &value);
        self.persist(&binding, true)
            .map_err(|_| "cannot reserve Kubernetes launch, check for an existing attempt")?;
        value["metadata"]["annotations"][TOKEN] = json!(binding.token);
        value["metadata"]["annotations"][DIGEST] = json!(binding.digest);
        let created = match self
            .cluster
            .api
            .mutate(Method::POST, self.kind, &value)
            .await
        {
            Ok(object) => object,
            Err(ApiFailure::Rejected(error)) => {
                self.forget()?;
                return Err(error);
            }
            Err(ApiFailure::Unknown(error)) => self.get(&mut binding).await?.ok_or(error)?,
        };
        self.check(&mut binding, &created)?;
        Ok((binding, created))
    }

    pub(super) async fn patch(&self, observed: &Value, mut updates: Value) -> Result<()> {
        let version = observed["metadata"]["resourceVersion"]
            .as_str()
            .ok_or("Kubernetes resource version unavailable")?;
        updates["metadata"]["uid"] = json!(uid(observed)?);
        updates["metadata"]["resourceVersion"] = json!(version);
        self.cluster
            .api
            .mutate(Method::PATCH, &self.path, &updates)
            .await?;
        Ok(())
    }

    pub(super) async fn delete(&self, observed: &Value) -> Result<()> {
        let body = json!({"preconditions":{"uid":uid(observed)?}});
        self.cluster
            .api
            .mutate(Method::DELETE, &self.path, &body)
            .await?;
        Ok(())
    }

    pub(super) async fn discard(&self) -> Result<bool> {
        let Some(mut binding) = self.load()? else {
            return Ok(true);
        };
        if let Some(value) = self.get(&mut binding).await? {
            if value["metadata"]["deletionTimestamp"].is_null() {
                self.delete(&value).await?;
            }
            return Ok(false);
        }
        self.forget()?;
        Ok(true)
    }
}
