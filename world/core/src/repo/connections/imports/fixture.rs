//! A Git fixture and a fake graph source that tests can fail, hang or hold.
use super::{
    Imports,
    load::{Loader, Source},
};
use crate::host::{Host, default_host, run_strings};
use opcore::api::{DependencyGraph, DependencyGraphEdge, DependencyKind};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::sync::Notify;

pub(crate) struct Fixture {
    pub dir: TempDir,
    pub root: String,
    pub head: String,
    fake: Arc<Fake>,
}

#[derive(Clone)]
pub(crate) enum Reply {
    Graph(DependencyGraph),
    Fail(String),
    Hang,
}

struct Fake {
    reply: Mutex<Reply>,
    calls: Mutex<Vec<(String, String)>>,
    hold: Mutex<Option<(mpsc::Sender<()>, Arc<Notify>)>>,
}

pub(crate) fn git(root: &str, args: &[&str]) -> String {
    let mut command = run_strings(&["git", "-c", "core.hooksPath=/dev/null", "-C", root]);
    command.extend(run_strings(args));
    let result = default_host().run(&command, None, 5, None);
    assert!(result.ok(), "{}", result.text());
    result.out.trim().into()
}

/// A graph as the linked opcore returns it.
pub(crate) fn graph(files: &[&str], edges: &[(&str, &str, DependencyKind)]) -> DependencyGraph {
    DependencyGraph {
        file_paths: files.iter().map(|file| (*file).into()).collect(),
        edges: edges
            .iter()
            .map(|&(source, target, kind)| DependencyGraphEdge {
                source: source.into(),
                target: target.into(),
                kind,
            })
            .collect(),
        files_truncated: false,
        edges_truncated: false,
        coverage: Default::default(),
        partial: false,
    }
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap().to_owned();
        git(&root, &["init", "-q"]);
        fs::write(
            dir.path().join("a.ts"),
            "import { b } from './b';\nexport const a = b;\n",
        )
        .unwrap();
        fs::write(dir.path().join("b.ts"), "export const b = 1;\n").unwrap();
        fs::write(dir.path().join("alone.ts"), "export const alone = 1;\n").unwrap();
        let mut reply = graph(
            &["a.ts", "alone.ts", "b.ts"],
            &[("a.ts", "b.ts", DependencyKind::Runtime)],
        );
        reply.coverage = json!({"files":3,"completeFiles":3,"future":{"fraction":0.5}})
            .as_object()
            .unwrap()
            .clone();
        let mut fixture = Self {
            dir,
            root,
            head: String::new(),
            fake: Arc::new(Fake {
                reply: Mutex::new(Reply::Graph(reply)),
                calls: Mutex::default(),
                hold: Mutex::default(),
            }),
        };
        fixture.commit();
        fixture
    }

    /// What the next graph build returns.
    pub fn reply(&self, reply: Reply) {
        *self.fake.reply.lock() = reply;
    }

    pub fn commit(&mut self) {
        git(&self.root, &["add", "."]);
        git(
            &self.root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "fixture",
                "--allow-empty",
            ],
        );
        self.head = git(&self.root, &["rev-parse", "HEAD"]);
    }

    pub fn service(&self) -> Arc<Imports> {
        self.service_with("fixture-1", Duration::from_secs(30))
    }

    pub fn service_with(&self, version: &str, timeout: Duration) -> Arc<Imports> {
        Arc::new(Imports::new(Loader {
            source: self.source(),
            version: version.into(),
            directory: self.dir.path().join("cache"),
            timeout,
        }))
    }

    fn source(&self) -> Source {
        let fake = self.fake.clone();
        Arc::new(move |repo, tree| {
            let fake = fake.clone();
            Box::pin(async move {
                fake.calls
                    .lock()
                    .push((repo.to_str().unwrap().into(), tree));
                let hold = fake.hold.lock().take();
                if let Some((started, release)) = hold {
                    let _ = started.send(());
                    release.notified().await;
                }
                let reply = fake.reply.lock().clone();
                match reply {
                    Reply::Graph(graph) => Ok(graph),
                    Reply::Fail(error) => Err(error),
                    Reply::Hang => std::future::pending().await,
                }
            })
        })
    }

    /// Every build's repository root and tree, in order.
    pub fn calls(&self) -> Vec<(String, String)> {
        self.fake.calls.lock().clone()
    }

    pub fn runs(&self) -> usize {
        self.fake.calls.lock().len()
    }
}

pub(crate) fn ready(service: &Imports, root: &str, commit: &str) -> Value {
    service.get(root, commit);
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut entries = service.entries.lock();
    loop {
        let entry = entries.get(root).unwrap();
        assert_eq!(entry.commit, commit);
        let value: Value = serde_json::from_slice(&entry.body).unwrap();
        if value["loading"] != true {
            return value;
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("graph did not finish");
        service.changed.wait_for(&mut entries, remaining);
    }
}

/// Holds the next graph build after it starts until this is dropped. The build signals the test
/// rather than the test polling, so it cannot race the background-priority worker.
pub(crate) struct Held {
    started: mpsc::Receiver<()>,
    release: Arc<Notify>,
}

impl Held {
    pub fn new(f: &Fixture) -> Self {
        let (started, receiver) = mpsc::channel();
        let release = Arc::new(Notify::new());
        *f.fake.hold.lock() = Some((started, release.clone()));
        Self {
            started: receiver,
            release,
        }
    }

    pub fn wait(&self) {
        self.started
            .recv_timeout(Duration::from_secs(30))
            .expect("graph build did not start");
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // A stored permit releases the build even if it has not reached its wait yet.
        self.release.notify_one();
    }
}
