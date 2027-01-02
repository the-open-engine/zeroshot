//! Normalize the supported PodTemplate subset before admission. The coordinator
//! authors all execution, credential, volume, and identity fields.
use super::{Api, Result};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const GATE: &str = "zeroshot.sh/bootstrap";
pub(super) const FINALIZER: &str = "zeroshot.sh/termination";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    pub(super) coordinator_namespace: String,
    pub(super) namespace: String,
    pub(super) instance: String,
    pub(super) image: String,
    pub(super) max_concurrent_runs: usize,
    pub(super) checkpoints: Checkpoints,
    pub(super) upstream_proxy: bool,
    pod_template: Option<Value>,
    pod_template_ref: Option<Reference>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    name: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Checkpoints {
    pub(super) enabled: bool,
    size: String,
    storage_class_name: Option<String>,
    access_mode: String,
}

fn label(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn resource_name(name: &str) -> bool {
    name.len() <= 253 && name.split('.').all(label)
}

impl Config {
    pub(super) fn validate(&self) -> Result<()> {
        if !label(&self.namespace)
            || !label(&self.coordinator_namespace)
            || self.namespace == self.coordinator_namespace
            || !label(&self.instance)
        {
            return Err(
                "a separate, valid Kubernetes worker namespace and release name are required"
                    .into(),
            );
        }
        if self.image.is_empty() || !(1..=32767).contains(&self.max_concurrent_runs) {
            return Err("check worker image and maxConcurrentRuns (1–32767)".into());
        }
        let pvc = &self.checkpoints;
        if pvc.enabled
            && (pvc.size.is_empty()
                || !matches!(
                    pvc.access_mode.as_str(),
                    "ReadWriteOnce" | "ReadWriteOncePod"
                ))
        {
            return Err("checkpoints require a size and ReadWriteOnce or ReadWriteOncePod".into());
        }
        if self.pod_template.is_some() == self.pod_template_ref.is_some() {
            return Err("set exactly one of podTemplate and podTemplateRef".into());
        }
        Ok(())
    }

    pub(super) fn claim(&self) -> Value {
        let pvc = &self.checkpoints;
        let mut value = json!({
            "apiVersion": "v1", "kind": "PersistentVolumeClaim",
            "metadata": {"labels":self.labels()},
            "spec":{"accessModes":[pvc.access_mode], "resources":{"requests":{"storage":pvc.size}}}
        });
        if let Some(class) = &pvc.storage_class_name {
            value["spec"]["storageClassName"] = json!(class);
        }
        value
    }

    pub(super) fn labels(&self) -> Value {
        json!({
            "app.kubernetes.io/name":"zeroshot-worker",
            "app.kubernetes.io/instance":self.instance,
            "app.kubernetes.io/component":"worker",
            "zeroshot.sh/coordinator-namespace":self.coordinator_namespace,
        })
    }

    pub(super) async fn resolve(&self, api: &Api) -> Result<Template> {
        let template = if let Some(reference) = &self.pod_template_ref {
            let name = &reference.name;
            if !resource_name(name) {
                return Err("invalid podTemplateRef.name".into());
            }
            let mut object = api
                .get(&format!("podtemplates/{name}"))
                .await?
                .ok_or("referenced PodTemplate does not exist")?;
            if object["metadata"]["name"] != *name
                || object["metadata"]["namespace"] != self.namespace
                || object["kind"] != "PodTemplate"
                || !object["metadata"]["deletionTimestamp"].is_null()
            {
                return Err("invalid referenced PodTemplate".into());
            }
            object["template"].take()
        } else {
            self.pod_template
                .clone()
                .ok_or("worker template unavailable")?
        };
        Template::normalize(self, template)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Template {
    pub(super) value: Value,
    pub(super) cpu: u32,
    pub(super) memory_mib: u64,
}

fn fields(value: &Value, path: &str, allowed: &[&str]) -> Result<()> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{path} must be an object"))?;
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unsupported worker field {path}.{key}"));
        }
    }
    Ok(())
}

fn security(context: &Value, container: bool) -> Result<()> {
    if context.is_null() {
        return Ok(());
    }
    let path = if container {
        "spec.containers[0].securityContext"
    } else {
        "spec.securityContext"
    };
    let mut allowed = vec!["runAsUser", "runAsGroup", "runAsNonRoot", "seccompProfile"];
    if container {
        allowed.extend([
            "privileged",
            "allowPrivilegeEscalation",
            "capabilities",
            "readOnlyRootFilesystem",
        ]);
    }
    fields(context, path, &allowed)?;
    for key in [
        "privileged",
        "allowPrivilegeEscalation",
        "readOnlyRootFilesystem",
        "runAsNonRoot",
    ] {
        if !context[key].is_null() && context[key] != false {
            return Err(format!("incompatible worker field {path}.{key}"));
        }
    }
    for key in ["runAsUser", "runAsGroup"] {
        if !context[key].is_null() && context[key] != 0 {
            return Err(format!("{path}.{key} must allow root startup"));
        }
    }
    if !context["seccompProfile"].is_null()
        && context["seccompProfile"] != json!({"type":"RuntimeDefault"})
    {
        return Err(format!("unsupported {path}.seccompProfile"));
    }
    if !context["capabilities"].is_null() {
        fields(
            &context["capabilities"],
            &format!("{path}.capabilities"),
            &["drop"],
        )?;
    }
    Ok(())
}

// Use the same integral forms as the API server, e.g. 1000m -> 1 and
// 2048Mi -> 2Gi. Never round a limit or use floating point for capacity.
fn quantity(value: &mut Value, section: &str, unit: &str) -> Result<u64> {
    let invalid = || format!("invalid spec.containers[0].resources.{section}.{unit}");
    let raw = value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned);
    let digits = raw.bytes().take_while(u8::is_ascii_digit).count();
    let mut number = raw[..digits].parse::<u64>().map_err(|_| invalid())?;
    let suffix = &raw[digits..];
    let (units, base): (&[&str], u64) = match (unit, suffix) {
        ("cpu", _) => (&["m", ""], 1000),
        ("memory", s) if s.ends_with('i') => (&["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei"], 1024),
        _ => (&["", "k", "M", "G", "T", "P", "E"], 1000),
    };
    let mut index = units
        .iter()
        .position(|s| *s == suffix)
        .ok_or_else(invalid)?;
    let amount = number
        .checked_mul(base.pow(index as u32))
        .ok_or_else(invalid)?;
    while index + 1 < units.len() && number % base == 0 {
        number /= base;
        index += 1;
    }
    *value = json!(format!("{number}{}", units[index]));
    Ok(amount)
}

fn resources(value: &mut Value) -> Result<(u32, u64)> {
    fields(
        value,
        "spec.containers[0].resources",
        &["requests", "limits"],
    )?;
    let requests = &mut value["requests"];
    fields(
        requests,
        "spec.containers[0].resources.requests",
        &["cpu", "memory"],
    )?;
    let cpu = quantity(&mut requests["cpu"], "requests", "cpu")?;
    let memory = quantity(&mut requests["memory"], "requests", "memory")?;
    if cpu < 1000 || memory < 1 << 20 {
        return Err("worker requests require at least one CPU and 1Mi of memory".into());
    }
    if let Some(limits) = value.get_mut("limits") {
        fields(
            limits,
            "spec.containers[0].resources.limits",
            &["cpu", "memory"],
        )?;
        for (key, request) in [("cpu", cpu), ("memory", memory)] {
            if let Some(limit) = limits.get_mut(key)
                && quantity(limit, "limits", key)? < request
            {
                return Err(format!(
                    "spec.containers[0].resources.limits.{key} below request"
                ));
            }
        }
        if limits.as_object().is_some_and(|map| map.is_empty()) {
            value
                .as_object_mut()
                .expect("checked resources")
                .remove("limits");
        }
    }
    Ok((
        u32::try_from(cpu / 1000).map_err(|_| "worker CPU count overflow")?,
        memory >> 20,
    ))
}

impl Template {
    pub(super) fn normalize(config: &Config, mut value: Value) -> Result<Self> {
        fields(&value, "podTemplate", &["metadata", "spec"])?;
        Self::metadata(config, &mut value["metadata"])?;
        let spec = &mut value["spec"];
        Self::pod(config, spec)?;
        let Some([worker]) = spec["containers"].as_array_mut().map(Vec::as_mut_slice) else {
            return Err("spec.containers must contain one target container".into());
        };
        let (cpu, memory_mib) = Self::worker(config, worker)?;
        Ok(Self {
            value,
            cpu,
            memory_mib,
        })
    }

    fn metadata(config: &Config, metadata: &mut Value) -> Result<()> {
        if metadata.is_null() {
            *metadata = json!({})
        }
        fields(
            metadata,
            "metadata",
            &["labels", "annotations", "creationTimestamp"],
        )?;
        let managed = config.labels();
        for key in ["labels", "annotations"] {
            if metadata[key].is_null() {
                metadata[key] = json!({})
            }
            let map = metadata[key]
                .as_object()
                .ok_or("invalid worker labels or annotations")?;
            for (k, v) in map {
                let reserved = k.starts_with("zeroshot.sh/") || !managed[k].is_null();
                if !v.is_string() || (reserved && (key != "labels" || managed[k] != *v)) {
                    return Err(format!("reserved or invalid metadata.{key}.{k}"));
                }
            }
        }
        metadata
            .as_object_mut()
            .expect("checked metadata")
            .remove("creationTimestamp");
        Ok(())
    }

    fn pod(config: &Config, spec: &mut Value) -> Result<()> {
        fields(
            spec,
            "spec",
            &[
                "containers",
                "serviceAccount",
                "serviceAccountName",
                "automountServiceAccountToken",
                "nodeSelector",
                "affinity",
                "tolerations",
                "runtimeClassName",
                "restartPolicy",
                "securityContext",
                "terminationGracePeriodSeconds",
                "dnsPolicy",
                "schedulerName",
                "enableServiceLinks",
            ],
        )?;
        if config.pod_template_ref.is_some() && spec["restartPolicy"].is_null() {
            return Err("set spec.restartPolicy to Never in the referenced PodTemplate".into());
        }
        for (key, allowed) in [
            ("automountServiceAccountToken", json!(false)),
            ("restartPolicy", json!("Never")),
            ("schedulerName", json!("default-scheduler")),
            ("dnsPolicy", json!("ClusterFirst")),
            ("enableServiceLinks", json!(false)),
        ] {
            if !spec[key].is_null() && spec[key] != allowed {
                return Err(format!("set spec.{key} to {allowed}"));
            }
            spec[key] = allowed;
        }
        if spec["serviceAccountName"].is_null() {
            spec["serviceAccountName"] = json!("default")
        }
        if !spec["serviceAccountName"]
            .as_str()
            .is_some_and(resource_name)
        {
            return Err("invalid spec.serviceAccountName".into());
        }
        if !spec["serviceAccount"].is_null() && spec["serviceAccount"] != spec["serviceAccountName"]
        {
            return Err("spec.serviceAccount must match serviceAccountName".into());
        }
        let map = spec.as_object_mut().expect("validated spec");
        map.remove("serviceAccount");
        if map
            .get("nodeSelector")
            .and_then(Value::as_object)
            .is_some_and(|m| m.is_empty())
        {
            map.remove("nodeSelector");
        }
        if map
            .get("tolerations")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            map.remove("tolerations");
        }
        security(&spec["securityContext"], false)
    }

    fn worker(config: &Config, worker: &mut Value) -> Result<(u32, u64)> {
        fields(
            worker,
            "spec.containers[0]",
            &[
                "name",
                "image",
                "resources",
                "imagePullPolicy",
                "terminationMessagePath",
                "terminationMessagePolicy",
                "securityContext",
            ],
        )?;
        if worker["name"] != "target" {
            return Err("spec.containers[0].name must be target".into());
        }
        for (key, default) in [
            ("terminationMessagePath", "/dev/termination-log"),
            ("terminationMessagePolicy", "File"),
        ] {
            if !worker[key].is_null() && worker[key] != default {
                return Err(format!("set spec.containers[0].{key} to {default}"));
            }
        }
        if (config.pod_template_ref.is_some() || !worker["image"].is_null())
            && worker["image"] != config.image
        {
            return Err("spec.containers[0].image must match the target release".into());
        }
        worker["image"] = json!(config.image);
        security(&worker["securityContext"], true)?;
        resources(&mut worker["resources"])
    }
}

// Check the stored object under the scheduling gate. Strip only known safe
// defaults before comparing the complete PodSpec, including env and mounts.
pub(super) fn verify_admitted(stored: &Value, requested: &Value) -> Result<()> {
    let meta = &stored["metadata"];
    if !meta["deletionTimestamp"].is_null()
        || meta["finalizers"] != json!([FINALIZER])
        || meta["labels"] != requested["metadata"]["labels"]
        || !meta["ownerReferences"].is_null()
    {
        return Err("worker metadata changed during admission".into());
    }
    let mut annotations = meta["annotations"].clone();
    if let Some(map) = annotations.as_object_mut() {
        map.remove("zeroshot.sh/launch-id");
        map.remove("zeroshot.sh/spec-hash");
    }
    if annotations != requested["metadata"]["annotations"] {
        return Err("worker annotations changed during admission".into());
    }
    let mut spec = stored["spec"].clone();
    let expected = &requested["spec"];
    if !spec.is_object() || spec["containers"].as_array().map(Vec::len) != Some(1) {
        return Err("invalid admitted worker pod spec".into());
    }
    strip_default(
        &mut spec,
        expected,
        "serviceAccount",
        &expected["serviceAccountName"],
    );
    strip_default(&mut spec, expected, "securityContext", &json!({}));
    strip_default(&mut spec, expected, "priority", &json!(0));
    strip_default(
        &mut spec,
        expected,
        "preemptionPolicy",
        &json!("PreemptLowerPriority"),
    );
    strip_default(
        &mut spec,
        expected,
        "terminationGracePeriodSeconds",
        &json!(30),
    );
    if let Some(tolerations) = spec.get_mut("tolerations").and_then(Value::as_array_mut) {
        let original = expected["tolerations"].as_array().map_or(0, Vec::len);
        if tolerations.len() > original && tolerations[original..].iter().all(default_toleration) {
            tolerations.truncate(original);
            if original == 0 && expected["tolerations"].is_null() {
                spec.as_object_mut()
                    .expect("checked spec")
                    .remove("tolerations");
            }
        }
    }
    let target = &mut spec["containers"][0];
    let worker = &expected["containers"][0];
    strip_default(
        target,
        worker,
        "terminationMessagePath",
        &json!("/dev/termination-log"),
    );
    strip_default(target, worker, "terminationMessagePolicy", &json!("File"));
    strip_default(target, worker, "imagePullPolicy", &json!("IfNotPresent"));
    strip_default(target, worker, "imagePullPolicy", &json!("Always"));
    if &spec != expected {
        let changed = spec
            .as_object()
            .into_iter()
            .flat_map(|m| m.keys())
            .chain(expected.as_object().into_iter().flat_map(|m| m.keys()))
            .find(|k| spec[*k] != expected[*k])
            .map_or("unknown", String::as_str);
        return Err(format!("worker spec.{changed} changed during admission"));
    }
    Ok(())
}

fn strip_default(value: &mut Value, expected: &Value, key: &str, default: &Value) {
    if expected[key].is_null()
        && &value[key] == default
        && let Some(map) = value.as_object_mut()
    {
        map.remove(key);
    }
}

fn default_toleration(value: &Value) -> bool {
    [
        "node.kubernetes.io/not-ready",
        "node.kubernetes.io/unreachable",
    ]
    .iter()
    .any(|k| {
        *value == json!({"key":k,"operator":"Exists","effect":"NoExecute","tolerationSeconds":300})
    })
}
