//! A standalone target owns the only refreshable login. Individual Codex processes
//! receive just the access token and account ID on their private app-server channel.
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::execution::platform::{FileAccess, ensure_private_directory, private_file};
use crate::native_v2_runner::{DriverControl, NodeRunnerError};

const LOGIN_HINT: &str =
    "ChatGPT login unavailable. Run codex login --device-auth inside the direct target.";
const CACHE_LIMIT: u64 = 128 * 1024;

pub struct DirectChatGpt {
    home: PathBuf,
    executable: PathBuf,
    refresh: Arc<Mutex<()>>,
}

#[derive(Deserialize)]
struct Cache {
    auth_mode: String,
    tokens: Tokens,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    account_id: String,
}

pub(super) struct WorkerLogin {
    owner: Arc<DirectChatGpt>,
    tokens: Tokens,
    refreshes: u8,
}

impl DirectChatGpt {
    /// The standalone image supplies a native binary, independent of the workspace PATH.
    pub fn for_target_image() -> io::Result<Option<Self>> {
        let executable = PathBuf::from("/opt/zeroshot/bin/codex");
        if !executable.is_file() {
            return Ok(None);
        }
        let home = PathBuf::from("/var/lib/zeroshot/chatgpt");
        ensure_private_directory(&home)?;
        Ok(Some(Self {
            home,
            executable,
            refresh: Arc::default(),
        }))
    }

    pub(crate) fn has_credentials(&self) -> bool {
        self.load().is_some()
    }

    fn load(&self) -> Option<Tokens> {
        let file = private_file(&self.home.join("auth.json"), FileAccess::Read).ok()?;
        if file.metadata().ok()?.len() > CACHE_LIMIT {
            return None;
        }
        let cache: Cache = serde_json::from_reader(file.take(CACHE_LIMIT)).ok()?;
        (cache.auth_mode == "chatgpt"
            && !cache.tokens.account_id.trim().is_empty()
            && !cache.tokens.access_token.trim().is_empty())
        .then_some(cache.tokens)
    }

    pub(super) fn login(self: &Arc<Self>) -> Result<WorkerLogin, NodeRunnerError> {
        let tokens = self
            .load()
            .ok_or_else(|| NodeRunnerError::AuthenticationRequired(LOGIN_HINT.into()))?;
        Ok(WorkerLogin {
            owner: self.clone(),
            tokens,
            refreshes: 0,
        })
    }

    async fn renew(self: &Arc<Self>, rejected: &Tokens) -> Option<Tokens> {
        let lock = self.refresh.clone().lock_owned().await;
        let current = self.load()?;
        if current.account_id != rejected.account_id {
            return None;
        }
        // Another worker may already have refreshed the rejected generation.
        if current.access_token != rejected.access_token {
            return Some(current);
        }
        // After rotation starts the owner must finish persisting it even if the
        // requesting run is cancelled. Other workers wait on the same lock.
        let owner = self.clone();
        tokio::spawn(async move {
            let _lock = lock;
            tokio::time::timeout(Duration::from_secs(12), owner.refresh_native()).await
        })
        .await
        .ok()?
        .ok()?
        .ok()?;

        let next = self.load()?;
        (next.account_id == rejected.account_id && next.access_token != rejected.access_token)
            .then_some(next)
    }

    async fn refresh_native(&self) -> io::Result<()> {
        let mut child = tokio::process::Command::new(&self.executable)
            .args([
                "app-server",
                "--listen",
                "stdio://",
                "-c",
                "cli_auth_credentials_store=\"file\"",
            ])
            .current_dir(&self.home)
            .env_clear()
            .env("HOME", &self.home)
            .env("CODEX_HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED", "1")
            .envs(crate::native_v2_hosting::process_forge_network())
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().expect("piped stdin");
        let mut output =
            BufReader::new(child.stdout.take().expect("piped stdout").take(1024 * 1024)).lines();
        let initialize = super::protocol::CodexProtocol::initialize();
        input
            .write_all(format!("{initialize}\n").as_bytes())
            .await?;
        response(&mut output, 0).await?;
        // Codex performs OAuth rotation and atomically persists its own refreshed cache.
        input.write_all(b"{\"method\":\"initialized\",\"params\":{}}\n{\"id\":1,\"method\":\"getAuthStatus\",\"params\":{\"includeToken\":false,\"refreshToken\":true}}\n").await?;
        response(&mut output, 1).await?;
        drop(input);
        drop(output);
        child.wait().await?;
        Ok(())
    }
}

async fn response(
    lines: &mut tokio::io::Lines<impl tokio::io::AsyncBufRead + Unpin>,
    id: u64,
) -> io::Result<()> {
    while let Some(line) = lines.next_line().await? {
        let reply: Value = serde_json::from_str(&line)?;
        if reply.get("method").is_none() && reply["id"] == id && reply["result"].is_object() {
            return Ok(());
        }
        if reply.get("id").is_some() {
            break;
        }
    }
    Err(io::Error::other("Codex login refresh failed"))
}

impl WorkerLogin {
    pub(super) fn token(&self) -> &str {
        &self.tokens.access_token
    }

    pub(super) fn credentials(&self) -> Value {
        json!({"accessToken":self.tokens.access_token,"chatgptAccountId":self.tokens.account_id,"chatgptPlanType":null})
    }

    pub(super) async fn refresh(
        &mut self,
        request: &Value,
        control: &DriverControl,
    ) -> Result<Value, String> {
        let id = &request["id"];
        let params = &request["params"];
        let previous = &params["previousAccountId"];
        if !(id.is_i64() || id.is_string())
            || params["reason"] != "unauthorized"
            || (!previous.is_null() && previous != &self.tokens.account_id)
            || self.refreshes >= 4
        {
            return Err(LOGIN_HINT.into());
        }
        self.refreshes += 1;
        let mut cancellation = control.cancellation();
        self.tokens = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err("Codex login refresh cancelled".into()),
            result = tokio::time::timeout(Duration::from_secs(15), self.owner.renew(&self.tokens)) =>
                result.ok().flatten().ok_or_else(|| LOGIN_HINT.to_owned())?,
        };
        Ok(json!({"id":id,"result":self.credentials()}))
    }
}

pub(crate) fn auth_conflict(name: &str) -> bool {
    super::LOCAL_ENVIRONMENT.contains(&name)
        || name.starts_with("LD_")
        || name.starts_with("DYLD_")
        || matches!(
            name,
            "NODE_OPTIONS"
                | "NODE_PATH"
                | "NODE_DEBUG"
                | "OPENSSL_CONF"
                | "OPENSSL_MODULES"
                | "OPENSSL_ENGINES"
                | "CODEX_ACCESS_TOKEN"
                | "CHATGPT_BASE_URL"
                | "CODEX_REFRESH_TOKEN_URL_OVERRIDE"
                | "CODEX_REVOKE_TOKEN_URL_OVERRIDE"
        )
}

#[cfg(all(test, unix))]
#[path = "chatgpt_tests.rs"]
mod tests;
