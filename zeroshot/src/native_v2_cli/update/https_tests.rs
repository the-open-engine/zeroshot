use std::collections::VecDeque;
use std::sync::Arc;

use super::*;

#[tokio::test]
async fn initial_http_is_rejected_without_contacting_the_destination() {
    let (listener, url) = local_listener();
    let client = http_client().unwrap();
    let error = latest_version_at(&client, &format!("{url}/latest?{SIGNED_QUERY}"))
        .await
        .assert_error()
        .to_string();
    assert_https_rejection(&error);
    assert_no_connection(&listener);
}

#[tokio::test]
async fn https_redirects_work_and_keep_the_existing_redirect_limit() {
    for redirects in [0, 1, 5, 6] {
        let server = TlsServer::start(|base| {
            let mut responses = vec![redirect(&format!("{base}/asset")); redirects];
            responses.push(fixed_response("200 OK", b"verified bytes"));
            responses
        });
        let result = download(&server.client(), &server.url("asset"), 64, "asset").await;
        let requests = server.finish();
        if redirects <= 5 {
            assert_eq!(result.assert_value(), b"verified bytes");
            assert_eq!(requests, redirects + 1);
        } else {
            let error = result.assert_error().to_string();
            assert!(error.contains("too many redirects"), "{error}");
            assert_eq!(requests, 6);
        }
    }
}

#[tokio::test]
async fn https_still_requires_a_trusted_certificate() {
    let server = TlsServer::start(|_| vec![fixed_response("200 OK", b"untrusted")]);
    let client = http_client_builder().no_proxy().build().unwrap();
    let error = download(&client, &server.url("asset"), 64, "asset")
        .await
        .assert_error()
        .to_string();
    assert!(error.to_lowercase().contains("certificate"), "{error}");
    assert_eq!(server.finish(), 0);
}

#[tokio::test]
async fn downgrade_rejections_redact_nested_urls_without_contacting_http() {
    for status in [301, 302, 303, 307, 308] {
        let (listener, destination) = local_listener();
        let server = TlsServer::start(|_| {
            vec![format!(
                "HTTP/1.1 {status} Redirect\r\nLocation: {destination}/private-asset?{SIGNED_QUERY}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ).into_bytes()]
        });
        let error = download(
            &server.client(),
            &server.url(&format!("signed-source?{SIGNED_QUERY}")),
            64,
            "release asset",
        )
        .await
        .assert_error()
        .to_string();
        assert_eq!(server.finish(), 1);
        assert_https_rejection(&error);
        assert!(!error.contains("private-asset"), "{error}");
        assert!(!error.contains("signed-source"), "{error}");
        assert_no_connection(&listener);
    }
}

#[tokio::test]
async fn rejected_release_downloads_preserve_executables_and_managed_skills() {
    const FIXTURE: &str = "ZEROSHOT_HTTPS_UPDATE_HOME";
    let Some(home) = std::env::var_os(FIXTURE).map(std::path::PathBuf::from) else {
        let home = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native_v2_cli::update::tests::https_tests::rejected_release_downloads_preserve_executables_and_managed_skills",
                "--nocapture",
            ])
            .env(FIXTURE, home.path())
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("CLAUDE_CONFIG_DIR", home.path().join(".claude"))
            .env_remove("ZEROSHOT_SKIP_SKILLS")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    };
    let native = tempfile::tempdir().unwrap();
    let (_, executable, restic) = release_target().unwrap();
    let current = native.path().join(executable);
    fs::write(&current, b"installed CLI").unwrap();
    fs::write(native.path().join(restic), b"installed Restic").unwrap();
    let old_skills = seed_managed_skills(&home);
    // Manifest, each skill, then archive: every download boundary must abort installation.
    for rejected_asset in 0..=SKILL_ASSETS.len() + 1 {
        let (listener, destination) = local_listener();
        let server = TlsServer::start(|_| {
            let mut responses = release_responses();
            responses[rejected_asset] = redirect(&format!("{destination}/asset?{SIGNED_QUERY}"));
            responses
        });
        for base in [&destination, &server.base_url] {
            let error = apply_release(
                &server.client(),
                InstalledRelease {
                    executable: &current,
                    version: ReleaseVersion([8, 2, 0]),
                },
                ReleaseVersion([8, 2, 1]),
                base,
            )
            .await
            .assert_error()
            .to_string();
            assert_https_rejection(&error);
            assert_eq!(fs::read(&current).unwrap(), b"installed CLI");
            assert_eq!(
                fs::read(native.path().join(restic)).unwrap(),
                b"installed Restic"
            );
            assert_eq!(fs::read_dir(native.path()).unwrap().count(), 2);
            for (path, bytes) in &old_skills {
                assert_eq!(fs::read(path).unwrap(), *bytes);
            }
            assert_no_connection(&listener);
        }
        assert_eq!(server.finish(), rejected_asset + 1);
    }
}

fn seed_managed_skills(home: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut seeded = Vec::new();
    for (name, _) in SKILL_ASSETS {
        let source = format!("---\nname: {name}\n---\nold skill\n");
        skill::prepare_named(name, source.into_bytes())
            .unwrap()
            .install()
            .unwrap();
        for root in [".agents", ".claude"] {
            let path = home.join(root).join("skills").join(name).join("SKILL.md");
            let bytes = fs::read(&path).unwrap();
            seeded.push((path, bytes));
        }
    }
    seeded
}

fn release_responses() -> Vec<Vec<u8>> {
    let (target, _, _) = release_target().unwrap();
    let mut assets = SKILL_ASSETS
        .iter()
        .map(|(name, filename)| {
            (
                filename.to_string(),
                format!("---\nname: {name}\n---\nnew skill\n").into_bytes(),
            )
        })
        .collect::<Vec<_>>();
    assets.push((
        format!("zeroshot-v8.2.1-{target}.tar.gz"),
        b"archive".to_vec(),
    ));
    let manifest = assets
        .iter()
        .map(|(filename, bytes)| format!("{:x}  {filename}\n", Sha256::digest(bytes)))
        .collect::<String>();
    let mut responses = vec![fixed_response("200 OK", manifest.as_bytes())];
    responses.extend(
        assets
            .iter()
            .map(|(_, bytes)| fixed_response("200 OK", bytes)),
    );
    responses
}

fn assert_https_rejection(error: &str) {
    assert!(error.contains("URL scheme is not allowed"), "{error}");
    for secret in [
        "http://",
        "https://",
        "X-Amz",
        "zeroshot-update-test-signature",
    ] {
        assert!(!error.contains(secret), "{error}");
    }
}

fn assert_no_connection(listener: &TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn redirect(url: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 302 Found\r\nLocation: {url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .into_bytes()
}

struct TlsServer {
    base_url: String,
    certificate: reqwest::Certificate,
    stop: mpsc::Sender<()>,
    thread: JoinHandle<usize>,
}

impl TlsServer {
    fn start(responses: impl FnOnce(&str) -> Vec<Vec<u8>>) -> Self {
        let rcgen::CertifiedKey { cert, key_pair } =
            rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
        let certificate = reqwest::Certificate::from_der(cert.der()).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            key_pair.serialize_der().try_into().unwrap(),
        )
        .unwrap();
        let (listener, url) = local_listener();
        let base_url = url.replacen("http:", "https:", 1);
        let mut responses = VecDeque::from(responses(&base_url));
        listener.set_nonblocking(true).unwrap();
        let (stop, stopped) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut requests = 0;
            while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let (socket, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("TLS accept failed: {error}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let connection = rustls::ServerConnection::new(Arc::new(config.clone())).unwrap();
                let mut stream = rustls::StreamOwned::new(connection, socket);
                // Certificate rejection is an expected client behavior in the trust test.
                if stream.conn.complete_io(&mut stream.sock).is_err() {
                    continue;
                }
                read_request_head(&mut stream);
                requests += 1;
                let response = responses
                    .pop_front()
                    .unwrap_or_else(|| fixed_response("200 OK", b"unexpected"));
                stream.write_all(&response).unwrap();
                stream.conn.send_close_notify();
                stream.flush().unwrap();
            }
            requests
        });
        Self {
            base_url,
            certificate,
            stop,
            thread,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base_url)
    }

    fn client(&self) -> reqwest::Client {
        http_client_builder()
            .no_proxy()
            .add_root_certificate(self.certificate.clone())
            .build()
            .unwrap()
    }

    fn finish(self) -> usize {
        let _ = self.stop.send(());
        self.thread.join().unwrap()
    }
}
