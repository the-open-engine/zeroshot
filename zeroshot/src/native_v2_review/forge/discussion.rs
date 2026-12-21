//! Top-level conversation comments. Page, text and timestamp checks apply to every forge.
use std::collections::HashSet;
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use crate::source_code_provider::{SourceCommentDestination, SourceDeliveryCredential, adapters::core};

pub(super) async fn read(
    destination: &SourceCommentDestination,
    token: &str,
    network: &core::network::ForgeNetwork,
) -> Result<Value, String> {
    let authority = core::comment_authority_on_network(
        core::GhCliAuthorityConfig::hosted(Default::default()),
        destination,
        Some(network.clone()),
    )
    .map_err(|e| e.to_string())?;
    let mut comments = Vec::new();
    let mut seen = HashSet::new();
    let mut remaining = 256 * 1024_usize;
    let mut omitted = false;
    'pages: for page in 1..=10 {
        let batch = authority
            .list_comments(destination, page, SourceDeliveryCredential::token(token))
            .await
            .map_err(|e| e.to_string())?;
        omitted = batch.has_more;
        for comment in batch.comments {
            authority
                .validate_comment(destination, &comment)
                .map_err(|e| e.to_string())?;
            if !seen.insert(comment.id.clone()) {
                continue;
            }
            let size = comment.body.len() + comment.author.len() + comment.id.len() + 128;
            let Some(next) = remaining.checked_sub(size) else {
                omitted = true;
                break 'pages;
            };
            remaining = next;
            let timestamp = comment
                .created_at
                .ok_or("forge omitted comment creation time")?;
            let time = OffsetDateTime::parse(&timestamp, &Rfc3339)
                .map_err(|_| "invalid forge comment creation time")?;
            comments.push((time, json!({"id":comment.id,"author":comment.author,"body":comment.body,"createdAt":timestamp})));
        }
        if !batch.has_more {
            break;
        }
    }
    comments.sort_by_key(|(time, _)| *time);
    Ok(
        json!({"comments":comments.into_iter().map(|(_,comment)|comment).collect::<Vec<_>>(),"order":"oldest_first","omitted":omitted}),
    )
}
