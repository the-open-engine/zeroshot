use super::*;
use super::metadata::{generated_body, generated_body_range, refresh_generated_body};
use super::wire::{IssueCommentWire, IssueWire, require_review_identity};

const LEGACY_UNMANAGED_BODY: &str = "Created by Zeroshot v2.";

pub(super) async fn connect_source_issue(
    authority: &GhCliDeliveryAuthority,
    request: &SourceReviewRequest,
    review: &SourceReviewReceipt,
    credential: SourceDeliveryCredential<'_>,
) -> Result<(), SourceDeliveryError> {
    let Some(issue) = request.source_issue.as_ref() else {
        return Ok(());
    };
    let wire = authority.pull_request(review, credential).await?;
    require_review_identity(&wire, review)?;
    let closing_reference = closing_reference(issue.number);
    if !body_has_closing_reference(wire.body.as_deref(), &closing_reference) {
        let body = refresh_pull_request_body(wire.body.as_deref(), request)?;
        let updated = authority
            .patch_review(
                review,
                (&json!({"body": body}), request.known_review.is_some()),
                credential,
            )
            .await?;
        if updated.body.as_deref() != Some(body.as_str()) {
            return Err(SourceDeliveryError::Rejected.with_context(
                "GitHub link source issue: returned PR body differs from the requested metadata",
            ));
        }
    }
    comment_on_source_issue(authority, request, review, credential).await
}

async fn comment_on_source_issue(
    authority: &GhCliDeliveryAuthority,
    request: &SourceReviewRequest,
    review: &SourceReviewReceipt,
    credential: SourceDeliveryCredential<'_>,
) -> Result<(), SourceDeliveryError> {
    let issue = request.source_issue.as_ref().ok_or_else(|| {
        SourceDeliveryError::Rejected
            .with_context("GitHub comment on source issue: source issue is missing")
    })?;
    let marker = delivery_comment_marker(&request.head_branch);
    let issue_number = issue.number.to_string();
    let path = repository_path(&review.repository, &["issues", &issue_number])?;
    let value = authority
        .rest(Request::get(&path), credential)
        .await
        .map_err(|error| error.with_context("GitHub read source issue"))?;
    let comments_path =
        repository_path(&review.repository, &["issues", &issue_number, "comments"])?;
    let issue_wire: IssueWire = serde_json::from_value(value).map_err(|_| {
        SourceDeliveryError::Rejected
            .with_context("GitHub read source issue: invalid issue response schema")
    })?;
    let last_comment_page = issue_wire.comments.saturating_sub(1) / 100 + 1;
    if has_delivery_marker(
        authority,
        (&comments_path, last_comment_page),
        &marker,
        credential,
    )
    .await?
    {
        return Ok(());
    }
    let body = format!(
        "Zeroshot opened pull request #{} for this issue.\n\n{}",
        review.review_id, marker,
    );
    authority
        .rest(
            Request::Rest {
                method: Method::POST,
                path: &comments_path,
                query: &[],
                body: Some(&json!({"body": body})),
            },
            credential,
        )
        .await
        .map_err(|error| error.with_context("GitHub comment on source issue"))?;
    Ok(())
}

async fn has_delivery_marker(
    authority: &GhCliDeliveryAuthority,
    (comments_path, last_comment_page): (&[&str], u64),
    marker: &str,
    credential: SourceDeliveryCredential<'_>,
) -> Result<bool, SourceDeliveryError> {
    for page in 1..=last_comment_page {
        let page = page.to_string();
        let value = authority
            .rest(
                Request::Rest {
                    method: Method::GET,
                    path: comments_path,
                    query: &[("per_page", "100"), ("page", &page)],
                    body: None,
                },
                credential,
            )
            .await
            .map_err(|error| error.with_context("GitHub read source issue comments"))?;
        let comments: Vec<IssueCommentWire> = serde_json::from_value(value).map_err(|_| {
            SourceDeliveryError::Rejected.with_context(
                "GitHub read source issue comments: invalid comment list response schema",
            )
        })?;
        if comments_have_marker(&comments, marker) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn closing_reference(issue_number: u64) -> String {
    format!("Closes #{issue_number}")
}

fn generated_review_content(request: &SourceReviewRequest) -> String {
    match (&request.source_issue, &request.issue_link) {
        (Some(issue), _) => format!(
            "{}\n\n{}",
            request.description,
            closing_reference(issue.number)
        ),
        (None, Some(link)) => format!("{}\n\n{link}", request.description),
        (None, None) => request.description.clone(),
    }
}

pub(super) fn pull_request_body(
    request: &SourceReviewRequest,
) -> Result<String, SourceDeliveryError> {
    generated_body(&generated_review_content(request))
}

pub(super) fn refresh_pull_request_body(
    current: Option<&str>,
    request: &SourceReviewRequest,
) -> Result<String, SourceDeliveryError> {
    if let Some(body) = current {
        if has_unowned_legacy_closing_reference(body)? {
            return Err(SourceDeliveryError::Rejected.with_context(
                "GitHub refresh PR: unowned legacy issue reference would be overwritten",
            ));
        }
    }
    refresh_generated_body(current, &generated_review_content(request))
}

fn has_unowned_legacy_closing_reference(body: &str) -> Result<bool, SourceDeliveryError> {
    let suffix = match generated_body_range(body)? {
        Some(range) => &body[range.end..],
        None => body.strip_prefix(LEGACY_UNMANAGED_BODY).unwrap_or_default(),
    };
    Ok(is_canonical_closing_reference_suffix(suffix))
}

fn is_canonical_closing_reference_suffix(suffix: &str) -> bool {
    let Some(line) = suffix.strip_prefix("\n\n") else {
        return false;
    };
    let line = line.split_once('\n').map_or(line, |(line, _)| line);
    line.strip_prefix("Closes #").is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn body_has_closing_reference(body: Option<&str>, closing_reference: &str) -> bool {
    body.is_some_and(|body| {
        body.lines()
            .any(|line| line.trim().eq_ignore_ascii_case(closing_reference))
    })
}

fn delivery_comment_marker(head_branch: &str) -> String {
    format!("<!-- zeroshot-delivery:{head_branch} -->")
}

fn comments_have_marker(comments: &[IssueCommentWire], marker: &str) -> bool {
    comments.iter().any(|comment| {
        comment
            .body
            .as_deref()
            .is_some_and(|body| body.contains(marker))
    })
}

#[cfg(test)]
#[path = "source_issue/tests.rs"]
mod tests;
