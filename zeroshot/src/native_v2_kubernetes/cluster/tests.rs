use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use tokio::{
    net::TcpListener,
    io::{AsyncReadExt, AsyncWriteExt},
};

use super::*;

const RUN: &str = "0192af4c-7b8c-744f-92d3-21cfaa1bc673";
const ATTEMPT: &str = "0192af4c-7b8c-744f-92d3-21cfaa1bc674";

fn template() -> Value {
    json!({
        "metadata":{"labels":{"zone":"sandbox"}},
        "spec":{"nodeSelector":{"kubernetes.io/os":"linux"},"containers":[{"name":"target",
             "resources":{"requests":{"cpu":"1500m","memory":"2Gi"}}}]}
    })
}

fn config() -> Value {
    json!({"namespace":"workers","instance":"demo","coordinatorNamespace":"coordinator",
        "image":"worker:1","maxConcurrentRuns":2,
        "checkpoints":{"enabled":true,"size":"2Gi","storageClassName":null,"accessMode":"ReadWriteOnce"},
        "upstreamProxy":true,"podTemplate":template()})
}

fn launch() -> Launch<'static> {
    Launch {
        run: RUN,
        attempt: ATTEMPT,
        bootstrap: "private-bootstrap",
        persistent: true,
        retained: false,
        relay: None,
    }
}

#[test]
fn validates_config_before_advertising_worker_resources() {
    let configuration: Config = serde_json::from_value(config()).unwrap();
    configuration.validate().unwrap();
    let t = Template::normalize(&configuration, template()).unwrap();
    assert_eq!((t.cpu, t.memory_mib), (1, 2048));
    let mut canonical = template();
    canonical["spec"]["containers"][0]["resources"] = json!({
        "requests":{"cpu":1,"memory":"2048Mi"},
        "limits":{"cpu":"1000m","memory":"2Gi"}
    });
    let t = Template::normalize(&configuration, canonical.clone()).unwrap();
    let resources = &t.value["spec"]["containers"][0]["resources"];
    assert_eq!(resources["requests"], json!({"cpu":"1","memory":"2Gi"}));
    assert_eq!(resources["limits"], resources["requests"]);
    canonical["spec"]["containers"][0]["resources"]["limits"]["cpu"] = json!("999m");
    assert!(Template::normalize(&configuration, canonical).is_err());
    for (key, value) in [
        ("hostPID", json!(true)),
        ("restartPolicy", json!("Always")),
        ("automountServiceAccountToken", json!(true)),
        ("volumes", json!([])),
        ("initContainers", json!([])),
    ] {
        let mut invalid = template();
        invalid["spec"][key] = value;
        assert!(
            Template::normalize(&configuration, invalid)
                .err()
                .unwrap()
                .contains(key)
        );
    }
    let mut invalid = template();
    invalid["spec"]["containers"][0]["terminationMessagePath"] = json!("/etc/passwd");
    assert!(Template::normalize(&configuration, invalid).is_err());
    let mut invalid = template();
    invalid["spec"]["containers"][0]["securityContext"] = json!({"privileged":true});
    assert!(Template::normalize(&configuration, invalid).is_err());
    let mut both = config();
    both["podTemplateRef"] = json!({"name":"other"});
    assert!(
        serde_json::from_value::<Config>(both)
            .unwrap()
            .validate()
            .is_err()
    );
}

#[derive(Default)]
struct Kube {
    objects: BTreeMap<String, Value>,
    lost_reply: bool,
    delay_create: bool,
    delayed: Option<Value>,
    mutate: bool,
    creates: usize,
}

impl Kube {
    fn request(&mut self, method: &str, path: &str, mut object: Value) -> Option<Value> {
        match method {
            "GET" => self.objects.get(path).cloned(),
            "POST" => {
                let id = format!("{path}/{}", object["metadata"]["name"].as_str().unwrap());
                self.creates += 1;
                object["metadata"]["uid"] = json!(format!("uid-{}", self.creates));
                object["metadata"]["resourceVersion"] = json!("1");
                if path == PODS {
                    assert_eq!(object["spec"]["schedulingGates"], json!([{"name":GATE}]));
                    if self.delay_create {
                        self.delayed = Some(object);
                        return None;
                    }
                    if self.mutate {
                        object["spec"]["containers"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"name":"unexpected"}));
                    }
                }
                assert!(self.objects.insert(id, object.clone()).is_none());
                if path == PODS && std::mem::take(&mut self.lost_reply) {
                    return None;
                }
                Some(object)
            }
            "PATCH" => {
                let target = self.objects.get_mut(path).unwrap();
                assert_eq!(object["metadata"]["uid"], target["metadata"]["uid"]);
                assert_eq!(
                    object["metadata"]["resourceVersion"],
                    target["metadata"]["resourceVersion"]
                );
                if object["spec"]["schedulingGates"] == json!([]) {
                    target["spec"]["schedulingGates"] = json!([]);
                    target["spec"]["nodeName"] = json!("worker-node");
                    target["status"] = json!({"phase":"Running","podIP":"10.0.0.1"});
                    return Some(target.clone());
                }
                assert_eq!(object["metadata"]["finalizers"], json!([]));
                self.objects.remove(path)
            }
            "DELETE" => {
                let target = self.objects.get_mut(path).unwrap();
                assert_eq!(target["metadata"]["uid"], object["preconditions"]["uid"]);
                if path.starts_with("pods/") {
                    target["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
                    return Some(target.clone());
                }
                self.objects.remove(path)
            }
            _ => panic!("unexpected method"),
        }
    }
}

async fn fixture(root: &Path) -> (Api, Arc<Mutex<Kube>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token = root.join("token");
    std::fs::write(&token, "service-account").unwrap();
    let api = Api::fixture(format!("http://{}", listener.local_addr().unwrap()), token);
    let state = Arc::new(Mutex::new(Kube::default()));
    let shared = state.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let mut bytes = vec![];
            while !bytes.ends_with(b"\r\n\r\n") {
                bytes.push(client.read_u8().await.unwrap());
            }
            let head = String::from_utf8(bytes).unwrap();
            let mut request = head.split_whitespace();
            let method = request.next().unwrap();
            let path = request.next().unwrap().trim_start_matches('/');
            let path = if method == "POST" {
                path.strip_suffix("?timeout=20s").unwrap()
            } else {
                path
            };
            let mut size = 0;
            for line in head.lines() {
                if let Some(n) = line.to_lowercase().strip_prefix("content-length: ") {
                    size = n.parse().unwrap()
                }
            }
            assert!(head.contains("Bearer service-account"));
            let mut bytes = vec![0; size];
            client.read_exact(&mut bytes).await.unwrap();
            let input = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let response = shared.lock().unwrap().request(method, path, input);
            if method == "POST" && response.is_none() {
                continue;
            }
            let code = if response.is_some() {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let data = response.unwrap_or_default().to_string();
            let wire = format!(
                "HTTP/1.1 {code}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{data}",
                data.len()
            );
            client.write_all(wire.as_bytes()).await.unwrap();
        }
    });
    (api, state)
}

async fn test_cluster(root: &Path) -> (Cluster, Arc<Mutex<Kube>>) {
    let (api, state) = fixture(root).await;
    let cluster = Cluster::new(root, serde_json::from_value(config()).unwrap(), api)
        .await
        .unwrap();
    (cluster, state)
}

#[tokio::test]
async fn resolves_uncertain_launch_once_and_waits_for_proven_termination() {
    let root = tempfile::tempdir().unwrap();
    let (cluster, state) = test_cluster(root.path()).await;
    state.lock().unwrap().lost_reply = true;
    let worker = cluster.launch(launch()).await.unwrap();
    assert_eq!(worker.ip.as_deref(), Some("10.0.0.1"));
    let path = cluster.object(PODS, ATTEMPT).unwrap().path;
    let key = cluster.object(SECRETS, ATTEMPT).unwrap().path;
    {
        let kube = state.lock().unwrap();
        assert_eq!(kube.creates, 3);
        assert_eq!(
            kube.objects[&key]["metadata"]["ownerReferences"][0]["uid"],
            worker.uid
        );
        assert!(
            !kube.objects[&path]
                .to_string()
                .contains("private-bootstrap")
        );
    }
    for file in std::fs::read_dir(&cluster.storage).unwrap() {
        assert!(
            !std::fs::read_to_string(file.unwrap().path())
                .unwrap()
                .contains("private-bootstrap")
        );
    }
    assert!(cluster.cleanup(ATTEMPT, Some("other")).await.is_err());
    assert!(!cluster.cleanup(ATTEMPT, Some(&worker.uid)).await.unwrap());
    assert!(!cluster.cleanup(ATTEMPT, Some(&worker.uid)).await.unwrap());
    state.lock().unwrap().objects.get_mut(&path).unwrap()["status"] =
        json!({"phase":"Failed","reason":"NodeLost"});
    assert!(!cluster.cleanup(ATTEMPT, Some(&worker.uid)).await.unwrap());
    assert!(!cluster.observe(ATTEMPT).await.unwrap().unwrap().stopped);
    state.lock().unwrap().objects.get_mut(&path).unwrap()["status"] = json!({"phase":"Failed"});
    assert!(!cluster.cleanup(ATTEMPT, Some(&worker.uid)).await.unwrap());
    state.lock().unwrap().objects.get_mut(&path).unwrap()["status"] =
        json!({"phase":"Failed","containerStatuses":[{"state":{"terminated":{"exitCode":137}}}]});
    assert!(!cluster.cleanup(ATTEMPT, Some(&worker.uid)).await.unwrap());
    assert!(!cluster.cleanup(ATTEMPT, Some(&worker.uid)).await.unwrap());
    assert!(cluster.cleanup(ATTEMPT, Some(&worker.uid)).await.unwrap());
    let claim = cluster.object(CLAIMS, RUN).unwrap().path;
    assert_eq!(state.lock().unwrap().objects.len(), 1);
    let mut successor = launch();
    successor.attempt = RUN;
    successor.retained = true;
    cluster.launch(successor).await.unwrap();
    assert_eq!(state.lock().unwrap().creates, 5);
    state.lock().unwrap().objects.get_mut(&claim).unwrap()["metadata"]["uid"] = json!("replaced");
    assert!(cluster.discard(RUN).await.is_err());
    assert!(state.lock().unwrap().objects.contains_key(&claim));
}

#[tokio::test]
async fn wake_only_reports_loss_for_a_missing_pinned_claim() {
    let root = tempfile::tempdir().unwrap();
    let (cluster, state) = test_cluster(root.path()).await;
    assert!(cluster.retained_claim(RUN).await.is_err());
    let claim = cluster.object(CLAIMS, RUN).unwrap();
    claim.create(cluster.config.claim()).await.unwrap();
    assert!(cluster.retained_claim(RUN).await.unwrap());
    state.lock().unwrap().objects.get_mut(&claim.path).unwrap()["metadata"]["uid"] =
        json!("foreign");
    assert!(cluster.retained_claim(RUN).await.is_err());
    state.lock().unwrap().objects.remove(&claim.path);
    assert!(!cluster.retained_claim(RUN).await.unwrap());
    std::fs::remove_file(root.path().join("token")).unwrap();
    assert!(cluster.retained_claim(RUN).await.is_err());
    assert_eq!(state.lock().unwrap().creates, 1);
}

#[tokio::test]
async fn restarted_cleanup_tracks_late_create_without_retry_or_secret() {
    let root = tempfile::tempdir().unwrap();
    let (api, state) = fixture(root.path()).await;
    let config: Config = serde_json::from_value(config()).unwrap();
    let cluster = Cluster::new(root.path(), config.clone(), api.clone())
        .await
        .unwrap();
    state.lock().unwrap().delay_create = true;
    let request = Launch {
        persistent: false,
        ..launch()
    };
    assert!(cluster.launch(request).await.is_err());
    drop(cluster);
    let cluster = Cluster::new(root.path(), config, api).await.unwrap();
    assert!(cluster.cleanup(ATTEMPT, None).await.is_err());
    {
        let mut kube = state.lock().unwrap();
        assert_eq!(kube.creates, 1);
        let late = kube.delayed.take().unwrap();
        kube.objects
            .insert(cluster.object(PODS, ATTEMPT).unwrap().path, late);
    }
    assert!(!cluster.cleanup(ATTEMPT, None).await.unwrap());
    assert!(!cluster.cleanup(ATTEMPT, None).await.unwrap());
    assert!(cluster.cleanup(ATTEMPT, None).await.unwrap());
    assert!(state.lock().unwrap().objects.is_empty());
}

#[tokio::test]
async fn refused_connection_releases_an_unsent_reservation() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    std::fs::write(&token, "service-account").unwrap();
    let bound = tokio::net::TcpSocket::new_v4().unwrap();
    bound.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let api = Api::fixture(format!("http://{}", bound.local_addr().unwrap()), token);
    let cluster = Cluster::new(root.path(), serde_json::from_value(config()).unwrap(), api)
        .await
        .unwrap();
    assert!(
        cluster
            .launch(launch())
            .await
            .unwrap_err()
            .contains("could not be sent")
    );
    assert!(
        cluster
            .object(CLAIMS, RUN)
            .unwrap()
            .load()
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn never_released_missing_pod_cannot_hold_a_slot_forever() {
    let root = tempfile::tempdir().unwrap();
    let (cluster, state) = test_cluster(root.path()).await;
    state.lock().unwrap().delay_create = true;
    assert!(cluster.launch(launch()).await.is_err());
    let pod = cluster.object(PODS, ATTEMPT).unwrap();
    assert!(cluster.cleanup(ATTEMPT, None).await.is_err());
    let mut binding = pod.load().unwrap().unwrap();
    binding.missing_since_ms = Some(binding.missing_since_ms.unwrap() - 120_000);
    pod.save(&binding).unwrap();
    assert!(cluster.cleanup(ATTEMPT, None).await.unwrap());
    assert!(pod.load().unwrap().is_none());
    assert!(!cluster.discard(RUN).await.unwrap());
    assert!(cluster.discard(RUN).await.unwrap());
    assert!(state.lock().unwrap().objects.is_empty());
}

#[tokio::test]
async fn released_worker_disappearance_does_not_authorize_reuse() {
    let root = tempfile::tempdir().unwrap();
    let (cluster, state) = test_cluster(root.path()).await;
    let worker = cluster.launch(launch()).await.unwrap();
    state
        .lock()
        .unwrap()
        .objects
        .remove(&cluster.object(PODS, ATTEMPT).unwrap().path);
    assert!(
        cluster
            .cleanup(ATTEMPT, Some(&worker.uid))
            .await
            .unwrap_err()
            .contains("quarantined")
    );
}

#[test]
fn reports_preparation_failures_without_echoing_kubernetes_messages() {
    let mut status =
        json!({"conditions":[{"reason":"Unschedulable","message":"unbound volume PVC"}]});
    assert_eq!(
        pending_reason(&status).as_deref(),
        Some("worker volume unavailable")
    );
    status["conditions"][0]["message"] = json!("unknown");
    assert_eq!(
        pending_reason(&status).as_deref(),
        Some("worker unschedulable")
    );
    status = json!({"containerStatuses":[{"state":{"waiting":{"reason":"ErrImagePull"}}}]});
    assert_eq!(
        pending_reason(&status).as_deref(),
        Some("worker image unavailable")
    );
}

#[tokio::test]
async fn mutating_admission_cannot_start_a_sidecar_or_mount_sensitive_data() {
    let root = tempfile::tempdir().unwrap();
    let (cluster, state) = test_cluster(root.path()).await;
    state.lock().unwrap().mutate = true;
    let mut request = launch();
    request.persistent = false;
    assert!(cluster.launch(request).await.is_err());
    let kube = state.lock().unwrap();
    assert_eq!(kube.creates, 1);
    let worker = kube.objects.values().next().unwrap();
    assert_eq!(worker["spec"]["schedulingGates"], json!([{"name":GATE}]));
    assert_eq!(worker["spec"]["volumes"][0]["emptyDir"], json!({}));
}

#[tokio::test]
async fn template_read_rejects_reference_drift_before_any_effects() {
    let root = tempfile::tempdir().unwrap();
    let (api, state) = fixture(root.path()).await;
    let mut config = config();
    config["podTemplateRef"] = json!({"name":"custom"});
    let mut template = config["podTemplate"].take();
    template["spec"]["restartPolicy"] = json!("Never");
    template["spec"]["containers"][0]["image"] = config["image"].clone();
    let path = "podtemplates/custom";
    state.lock().unwrap().objects.insert(path.into(),json!({
       "kind":"PodTemplate","metadata":{"name":"custom","namespace":"workers"},"template":template
    }));
    let cluster = Cluster::new(root.path(), serde_json::from_value(config).unwrap(), api)
        .await
        .unwrap();
    state.lock().unwrap().objects.get_mut(path).unwrap()["template"]["metadata"]["labels"]["zone"] =
        json!("production");
    assert!(cluster.launch(launch()).await.is_err());
    state.lock().unwrap().objects.remove(path);
    assert!(cluster.validate_template().await.is_err());
    assert_eq!(state.lock().unwrap().creates, 0);
}
