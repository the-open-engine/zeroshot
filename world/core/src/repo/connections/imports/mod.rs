//! Canonical-head import graphs. HTTP reads memory; one low-priority worker builds them with the
//! linked opcore library.
mod load;
pub(crate) mod wire;
use axum::body::Bytes;
use load::Loader;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::watch;
use wire::ImportResponse;

struct Entry {
    commit: String,
    body: Bytes,
    response: Arc<ImportResponse>,
}
type Entries = Arc<Mutex<HashMap<String, Entry>>>;
type Job = (String, String);

pub(crate) struct Imports {
    entries: Entries,
    #[cfg(all(test, unix))]
    changed: Arc<parking_lot::Condvar>,
    sender: Option<mpsc::Sender<Job>>,
    stop: watch::Sender<bool>,
    worker: Option<JoinHandle<()>>,
}

impl Default for Imports {
    fn default() -> Self {
        Self::new(Loader {
            source: load::linked_opcore(),
            version: load::LINKED_OPCORE.into(),
            directory: crate::host::home_dir().join(".cache/zeroshot-world/imports-v1"),
            timeout: Duration::from_secs(30),
        })
    }
}

impl Imports {
    fn new(loader: Loader) -> Self {
        let entries = Entries::default();
        #[cfg(all(test, unix))]
        let changed = Arc::new(parking_lot::Condvar::new());
        #[cfg(all(test, unix))]
        let notify = changed.clone();
        let (stop, mut stopping) = watch::channel(false);
        let (sender, receiver) = mpsc::channel::<Job>();
        let cache = entries.clone();
        let worker = thread::spawn(move || {
            crate::host::lower_thread_priority();
            // One runtime for the worker's lifetime. opcore's blocking analysis threads start here,
            // so they also run at background priority.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .on_thread_start(crate::host::lower_thread_priority)
                .build()
                .map_err(|error| format!("import worker could not start: {error}"));
            for (root, commit) in receiver {
                if *stopping.borrow() {
                    break;
                }
                if cache
                    .lock()
                    .get(&root)
                    .is_none_or(|entry| entry.commit != commit)
                {
                    continue;
                }
                let response = match &runtime {
                    Ok(runtime) => runtime.block_on(loader.load(&root, &commit, &mut stopping)),
                    Err(error) => Some(ImportResponse::unavailable(error.as_str())),
                };
                let Some(response) = response else { break };
                let response = Arc::new(response);
                let body = response.bytes();
                let mut entries = cache.lock();
                if let Some(entry) = entries
                    .get_mut(&root)
                    .filter(|entry| entry.commit == commit)
                {
                    entry.body = body;
                    entry.response = response;
                    #[cfg(all(test, unix))]
                    notify.notify_all();
                }
            }
            // Shutdown must not wait for an abandoned build's blocking analysis to finish.
            if let Ok(runtime) = runtime {
                runtime.shutdown_background();
            }
        });
        Self {
            entries,
            #[cfg(all(test, unix))]
            changed,
            sender: Some(sender),
            stop,
            worker: Some(worker),
        }
    }

    pub(crate) fn get(&self, root: &str, commit: &str) -> Bytes {
        self.cached(root, commit).0
    }

    pub(crate) fn graph(&self, root: &str, commit: &str) -> Arc<ImportResponse> {
        self.cached(root, commit).1
    }

    fn cached(&self, root: &str, commit: &str) -> (Bytes, Arc<ImportResponse>) {
        let mut entries = self.entries.lock();
        if let Some(entry) = entries.get(root).filter(|entry| entry.commit == commit) {
            return (entry.body.clone(), entry.response.clone());
        }
        let response = Arc::new(ImportResponse::Loading { loading: true });
        let body = response.bytes();
        entries.insert(
            root.into(),
            Entry {
                commit: commit.into(),
                body: body.clone(),
                response: response.clone(),
            },
        );
        if let Some(sender) = &self.sender {
            let _ = sender.send((root.into(), commit.into()));
        }
        (body, response)
    }
}

impl Drop for Imports {
    fn drop(&mut self) {
        // Abandons the build in progress and discards queued work.
        self.stop.send_replace(true);
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
#[cfg(unix)]
pub(crate) mod fixture;
#[cfg(all(test, unix))]
mod tests;
