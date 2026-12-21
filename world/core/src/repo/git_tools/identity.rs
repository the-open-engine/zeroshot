//! Public repository identity derived from the origin, with a source-local fallback.
use sha2::{Digest, Sha256};
use url::Url;

pub(super) fn repository_id(origin: Option<&str>, canonical_root: &str) -> String {
    origin
        .and_then(remote_id)
        .unwrap_or_else(|| format!("local:{:x}", Sha256::digest(canonical_root.as_bytes())))
}

pub(super) fn parse_remote(remote: &str) -> Option<Url> {
    if remote.contains("://") {
        Url::parse(remote).ok()
    } else {
        let (host, path) = remote.split_once(':')?;
        if host.contains('/') || host.contains('\\') || host.len() <= 1 {
            return None;
        }
        Url::parse(&format!("ssh://{host}/{path}")).ok()
    }
}

/// Credential-free repository alias shared by SSH and web remotes. Hosts and
/// nondefault ports remain part of the identity; repository path case is retained.
pub fn remote_id(remote: &str) -> Option<String> {
    let url = parse_remote(remote)?;
    if !matches!(url.scheme(), "https" | "http" | "git" | "ssh") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let path = url.path().trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if path.is_empty() {
        return None;
    }
    let port = url
        .port()
        .filter(|p| !matches!((url.scheme(), p), ("ssh", 22) | ("git", 9418)));
    let authority = port.map_or_else(|| host.clone(), |p| format!("{host}:{p}"));
    Some(format!("{authority}/{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_identity_is_independent_of_transport_credentials_and_checkout() {
        let first = repository_id(Some("git@forge.example:Org/api.git"), "/a");
        assert_eq!(first, "forge.example/Org/api");
        assert_eq!(
            first,
            repository_id(
                Some("https://user:pass@forge.example/Org/api.git?key=private"),
                "/b"
            )
        );
        assert_eq!(
            first,
            repository_id(Some("ssh://git@forge.example:22/Org/api.git"), "/c")
        );
        assert_ne!(
            first,
            repository_id(Some("ssh://forge.example:2222/Org/api"), "/a")
        );
        assert_ne!(
            first,
            repository_id(Some("https://forge.example/other/api"), "/a")
        );
        assert_ne!(repository_id(None, "/a/api"), repository_id(None, "/b/api"));
    }
}
