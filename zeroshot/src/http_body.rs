//! Bounded HTTP response bodies, shared by forge adapters and issue trackers.
use url::Position;

/// Why a bounded body could not be read.
pub(crate) enum BodyFailure {
    /// The declared or received length passed the bound.
    TooLarge,
    /// Reading a chunk failed. `source` is the response URL up to its path.
    Transport {
        source: String,
        error: reqwest::Error,
    },
}

/// Reads the whole body when it stays within `maximum_bytes`.
pub(crate) async fn bounded_body(
    mut response: reqwest::Response,
    maximum_bytes: usize,
) -> Result<Vec<u8>, BodyFailure> {
    if response
        .content_length()
        .is_some_and(|length| length > maximum_bytes as u64)
    {
        return Err(BodyFailure::TooLarge);
    }
    let source = response.url()[..Position::AfterPath].to_owned();
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len().saturating_add(chunk.len()) > maximum_bytes {
                    return Err(BodyFailure::TooLarge);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(bytes),
            Err(error) => return Err(BodyFailure::Transport { source, error }),
        }
    }
}
