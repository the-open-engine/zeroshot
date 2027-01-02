//! A private PATH launcher survives the harness's environment filtering. Its
//! login is valid only through this attempt's authenticated loopback bridge.
use std::{
    ffi::OsString,
    fs, io,
    os::unix::fs::PermissionsExt as _,
    path::Path,
    process::{Command, ExitStatus},
};

use openengine_cluster_protocol::{UpstreamCli, UpstreamProxy};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    login: UpstreamCli,
    proxy: String,
    ca: String,
}

fn host(login: &UpstreamCli) -> Option<String> {
    let url = reqwest::Url::parse(&login.origin).ok()?;
    let placeholder = login.placeholder.strip_prefix("zs_credential_")?;
    if url.scheme() != "https"
        || url.origin().ascii_serialization() != login.origin
        || url.port_or_known_default() != Some(443)
        || uuid::Uuid::parse_str(&login.organization).is_err()
        || placeholder.len() != 43
        || !placeholder
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return None;
    }
    Some(url.host_str()?.to_owned())
}

pub(super) fn validated(scope: &UpstreamProxy) -> Result<Option<UpstreamCli>, ()> {
    let Some(login) = &scope.cli else {
        return Ok(None);
    };
    let host = host(login).ok_or(())?;
    if !super::granted(scope, &host) {
        return Err(());
    }
    Ok(Some(login.clone()))
}

fn failure() -> io::Error {
    io::Error::other("Platform CLI bootstrap unavailable")
}

fn quoted(path: &Path) -> io::Result<String> {
    Ok(format!(
        "'{}'",
        path.to_str().ok_or_else(failure)?.replace('\'', "'\\''")
    ))
}

pub(super) fn install(
    login: UpstreamCli,
    proxy: String,
    ca: String,
) -> io::Result<tempfile::TempDir> {
    let directory = tempfile::Builder::new().prefix("zeroshot-cli-").tempdir()?;
    let root = directory.path();
    if root
        .to_str()
        .is_none_or(|p| p.contains(':') || !root.is_absolute())
    {
        return Err(failure());
    }
    let descriptor = root.join("login.json");
    let launcher = root.join("zeroshot");
    let bytes = serde_json::to_vec(&Bootstrap { login, proxy, ca })?;
    fs::write(&descriptor, bytes)?;
    let program = format!(
        "#!/bin/sh\nexec {} __registered-cli {} \"$@\"\n",
        quoted(&std::env::current_exe()?)?,
        quoted(&descriptor)?
    );
    fs::write(&launcher, program)?;
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o555))?;
    fs::set_permissions(&descriptor, fs::Permissions::from_mode(0o400))?;
    Ok(directory)
}

/// Internal launcher invoked by the per-attempt wrapper, never by the target service.
pub fn launch(path: &Path, arguments: &[OsString]) -> io::Result<ExitStatus> {
    let bootstrap: Bootstrap = serde_json::from_slice(&fs::read(path)?)?;
    let home = tempfile::tempdir()?;
    let mut process = Command::new(std::env::current_exe()?);
    configure(&mut process, home.path(), bootstrap, arguments)?;
    process.args(arguments).status()
}

fn configure(
    process: &mut Command,
    home: &Path,
    bootstrap: Bootstrap,
    arguments: &[OsString],
) -> io::Result<()> {
    use crate::native_v2_cli::{parse_native_v2_args, selected_target};
    let Bootstrap { login, proxy, ca } = bootstrap;
    host(&login).ok_or_else(failure)?;
    // A fresh registry cannot be redirected by a previous target mutation. No
    // operator configuration, keyring, home or ambient API key is consulted.
    crate::native_v2_target::seed_registered_cli(&home.join("targets.json"), &login.origin)
        .map_err(|_| failure())?;
    process
        .env("HOME", home)
        .env("ZEROSHOT_CONFIG_DIR", home)
        .env("ZEROSHOT_CREDENTIAL_STORE", "file")
        .env_remove("ZEROSHOT_API_KEY")
        .env_remove("ZEROSHOT_ORGANIZATION");
    if parse_native_v2_args(arguments.iter().cloned())
        .is_ok_and(|command| selected_target(&command) == Some("platform"))
    {
        process
            .env("ZEROSHOT_API_KEY", login.placeholder)
            .env("ZEROSHOT_ORGANIZATION", login.organization)
            .env("HTTPS_PROXY", &proxy)
            .env("https_proxy", proxy)
            .env("NO_PROXY", "")
            .env("no_proxy", "")
            .env("SSL_CERT_FILE", ca);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
