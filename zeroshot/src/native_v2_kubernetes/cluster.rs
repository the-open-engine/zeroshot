//! Namespaced lifecycle for one-shot Kubernetes worker pods. The run owner
//! serializes changes to a given run. No request that lost its reply is replayed.
mod api;
mod ownership;
mod template;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use api::Api;
use ownership::uid;
use template::{Config, Template, FINALIZER, GATE};

type Result<T> = std::result::Result<T, String>;
const PODS: &str = "pods";
const CLAIMS: &str = "persistentvolumeclaims";
const SECRETS: &str = "secrets";

#[derive(Clone)]
pub(super) struct Cluster {
    config: Config,
    api: Api,
    template: Template,
    storage: PathBuf,
    pub(super) max_concurrent_runs: usize,
    pub(super) checkpoints: bool,
    pub(super) upstream_proxy: bool,
    pub(super) cpu: u32,
    pub(super) memory_mib: Option<u64>,
    pub(super) relay: Option<String>,
}

pub(super) struct Launch<'a> {
    pub(super) run: &'a str,
    pub(super) attempt: &'a str,
    pub(super) bootstrap: &'a str,
    pub(super) persistent: bool,
    pub(super) retained: bool,
    pub(super) relay: Option<&'a str>,
}

#[derive(Debug)]
pub(super) struct Pod {
    pub(super) uid: String,
    pub(super) ip: Option<String>,
    pub(super) stopped: bool,
    pub(super) reason: Option<String>,
}

impl Cluster {
    pub(super) async fn load(storage: &Path) -> Result<Self> {
        let path = std::env::var_os("ZEROSHOT_KUBERNETES_CONFIG")
            .ok_or("missing Kubernetes configuration path")?;
        let bytes = std::fs::read(path).map_err(|_| "cannot read Kubernetes configuration")?;
        let config: Config =
            serde_json::from_slice(&bytes).map_err(|_| "invalid Kubernetes configuration")?;
        config.validate()?;
        let api = Api::in_cluster(&config.namespace)?;
        Self::new(storage, config, api).await
    }

    async fn new(root: &Path, config: Config, api: Api) -> Result<Self> {
        let storage = root.join("kubernetes-objects");
        crate::execution::platform::ensure_private_directory(&storage)
            .map_err(|_| "cannot open Kubernetes object storage")?;
        let template = config.resolve(&api).await?;
        let relay = config.upstream_proxy.then(|| {
            format!(
                "{}-relay.{}.svc:8083",
                config.instance, config.coordinator_namespace
            )
        });
        Ok(Self {
            api,
            storage,
            max_concurrent_runs: config.max_concurrent_runs,
            checkpoints: config.checkpoints.enabled,
            upstream_proxy: config.upstream_proxy,
            cpu: template.cpu,
            memory_mib: Some(template.memory_mib),
            config,
            template,
            relay,
        })
    }

    pub(super) async fn validate_template(&self) -> Result<()> {
        if self.config.resolve(&self.api).await? != self.template {
            return Err(
                "worker PodTemplate changed, roll out the target to refresh capacity".into(),
            );
        }
        Ok(())
    }

    pub(super) async fn launch(&self, request: Launch<'_>) -> Result<Pod> {
        self.validate_template().await?;
        if request.relay.is_some() && request.relay != self.relay.as_deref() {
            return Err("invalid worker proxy address".into());
        }
        if request.persistent && !self.checkpoints || request.retained && !request.persistent {
            return Err("durable worker storage unavailable".into());
        }
        let pod = self.object(PODS, request.attempt)?;
        let secret = self.object(SECRETS, request.attempt)?;
        let claim = self.object(CLAIMS, request.run)?;
        if request.persistent {
            if request.retained {
                claim.require().await?;
            } else {
                claim.create(self.config.claim()).await?;
            }
        }
        let body = self.worker(&request, &pod.name, &claim.name);
        let (mut binding, admitted) = pod.create(body).await?;
        let manifest = binding.manifest.as_ref().ok_or("missing worker spec")?;
        template::verify_admitted(&admitted, manifest)?;
        let owner = json!({"apiVersion":"v1","kind":"Pod","name":pod.name,
            "uid":uid(&admitted)?,"controller":true});
        let (_, key) = secret
            .create(json!({
                "apiVersion":"v1","kind":"Secret","immutable":true,
                "metadata":{"labels":self.config.labels(),"ownerReferences":[owner]},
                "stringData":{"key":request.bootstrap}
            }))
            .await?;
        if key["immutable"] != true
            || key["metadata"]["ownerReferences"] != json!([owner])
            || !key["metadata"]["deletionTimestamp"].is_null()
        {
            return Err("worker bootstrap Secret ownership changed".into());
        }
        if request.persistent {
            claim.require().await?;
        }
        // Scheduling-gated pods may have received a scheduler status update
        // during bootstrap. Recheck the stored spec at the version we release.
        let admitted = pod.require().await?;
        template::verify_admitted(&admitted, manifest)?;
        // After sending this patch there may be a writer, even on timeout.
        binding.released = true;
        pod.save(&binding)?;
        pod.patch(&admitted, json!({"spec":{"schedulingGates":[]}}))
            .await?;
        self.observe(request.attempt)
            .await?
            .ok_or_else(|| "worker pod missing".into())
    }

    fn worker(&self, request: &Launch<'_>, name: &str, claim: &str) -> Value {
        let mut body = self.template.value.clone();
        body["apiVersion"] = json!("v1");
        body["kind"] = json!("Pod");
        body["metadata"]["finalizers"] = json!([FINALIZER]);
        for (k, v) in self.config.labels().as_object().expect("worker labels") {
            body["metadata"]["labels"][k] = v.clone();
        }
        let spec = &mut body["spec"];
        spec["schedulingGates"] = json!([{"name":GATE}]);
        spec["volumes"] = if request.persistent {
            json!([{"name":"data","persistentVolumeClaim":{"claimName":claim}}])
        } else {
            json!([{"name":"data","emptyDir":{}}])
        };
        let worker = &mut spec["containers"][0];
        worker["volumeMounts"] = json!([{"name":"data","mountPath":"/var/lib/zeroshot"}]);
        worker["args"] = json!([
            "target",
            "serve",
            "--listen",
            "0.0.0.0:8080",
            "--storage",
            "/var/lib/zeroshot/native-v2",
            "--public-origin",
            "http://127.0.0.1:8080"
        ]);
        let mut env = vec![
            json!({"name":"ZEROSHOT_KUBERNETES_WORKER","value":"1"}),
            json!({"name":"ZEROSHOT_TARGET_BOOTSTRAP_KEY",
                "valueFrom":{"secretKeyRef":{"name":name,"key":"key"}}}),
        ];
        for key in [
            "ZEROSHOT_PROVIDER_RETRY_TIMEOUT",
            "ZEROSHOT_SUBSCRIPTION_WAIT_TIMEOUT",
        ] {
            if let Ok(value) = std::env::var(key)
                && !value.is_empty()
            {
                env.push(json!({"name":key,"value":value}));
            }
        }
        if let Some(relay) = request.relay {
            env.push(json!({"name":"ZEROSHOT_KUBERNETES_RELAY","value":relay}));
        }
        worker["env"] = Value::Array(env);
        body
    }

    pub(super) async fn observe(&self, attempt: &str) -> Result<Option<Pod>> {
        let pod = self.object(PODS, attempt)?;
        let Some(mut binding) = pod.load()? else {
            return Ok(None);
        };
        let Some(value) = pod.get(&mut binding).await? else {
            return Ok(None);
        };
        let stopped = terminated(&value);
        let status = &value["status"];
        let ip = if !stopped
            && binding.released
            && status["phase"] == "Running"
            && value["metadata"]["deletionTimestamp"].is_null()
        {
            status["podIP"]
                .as_str()
                .and_then(|s| s.parse::<std::net::IpAddr>().ok())
                .map(|a| a.to_string())
        } else {
            None
        };
        let reason = pending_reason(status);
        Ok(Some(Pod {
            uid: uid(&value)?.into(),
            ip,
            stopped,
            reason,
        }))
    }

    pub(super) async fn cleanup(&self, attempt: &str, expected: Option<&str>) -> Result<bool> {
        let pod = self.object(PODS, attempt)?;
        let Some(mut binding) = pod.load()? else {
            return Ok(true);
        };
        if let Some(value) = pod.get(&mut binding).await? {
            let observed = uid(&value)?;
            if expected.is_some_and(|id| id != observed) {
                return Err("worker UID changed during removal".into());
            }
            if value["metadata"]["deletionTimestamp"].is_null() {
                pod.delete(&value).await?;
                return Ok(false);
            }
            // A delete timestamp, unreachable kubelet or missing heartbeat is
            // not evidence that a scheduled pod has released its volume.
            if !value["spec"]["nodeName"].is_null() && !terminated(&value) {
                return Ok(false);
            }
            binding.terminated = true;
            pod.save(&binding)?;
            if let Some(finalizers) = value["metadata"]["finalizers"].as_array()
                && finalizers.iter().any(|v| v == FINALIZER)
            {
                let remaining = finalizers
                    .iter()
                    .filter(|v| *v != FINALIZER)
                    .collect::<Vec<_>>();
                pod.patch(&value, json!({"metadata":{"finalizers":remaining}}))
                    .await?;
            }
            return Ok(false);
        }
        if binding.released && !binding.terminated {
            return Err(
                "worker disappeared without termination evidence, storage quarantined".into(),
            );
        }
        if !self.object(SECRETS, attempt)?.discard().await? {
            return Ok(false);
        }
        pod.forget()?;
        Ok(true)
    }

    pub(super) async fn retained_claim(&self, run: &str) -> Result<bool> {
        self.object(CLAIMS, run)?.pinned_exists().await
    }

    pub(super) async fn discard(&self, run: &str) -> Result<bool> {
        self.object(CLAIMS, run)?.discard().await
    }
}

fn terminated(value: &Value) -> bool {
    let status = &value["status"];
    // Node loss and garbage collection can synthesize Failed without a
    // kubelet observing the final container exit.
    let conditions = status["conditions"].as_array().into_iter().flatten();
    if !matches!(status["phase"].as_str(), Some("Failed" | "Succeeded"))
        || matches!(
            status["reason"].as_str(),
            Some("NodeLost" | "NodeUnreachable")
        )
        || conditions.clone().any(|c| c["reason"] == "DeletionByPodGC")
    {
        return false;
    }
    let exit = &status["containerStatuses"][0]["state"]["terminated"];
    // Kubelet can confirm a torn-down sandbox without a container exit,
    // e.g. when it could never pull the image.
    (exit["exitCode"].is_i64() && exit["reason"] != "ContainerStatusUnknown")
        || conditions
            .into_iter()
            .any(|c| c["type"] == "PodReadyToStartContainers" && c["status"] == "False")
}

fn pending_reason(status: &Value) -> Option<String> {
    for condition in status["conditions"].as_array().into_iter().flatten() {
        if condition["reason"] == "Unschedulable" {
            let volume = condition["message"]
                .as_str()
                .is_some_and(|v| v.contains("PersistentVolume") || v.contains("volume"));
            return Some(
                if volume {
                    "worker volume unavailable"
                } else {
                    "worker unschedulable"
                }
                .to_owned(),
            );
        }
    }
    let waiting = &status["containerStatuses"][0]["state"]["waiting"]["reason"];
    match waiting.as_str() {
        Some("ErrImagePull" | "ImagePullBackOff" | "InvalidImageName") => {
            Some("worker image unavailable".into())
        }
        Some("CreateContainerConfigError" | "CreateContainerError") => {
            Some("worker configuration unavailable".into())
        }
        _ => None,
    }
}
