//! The map page, with the first snapshot written into it so the opening frame needs no extra request.
use std::borrow::Cow;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{
    assets,
    http::{HTML, body},
};

const SLOT: &str = r#"<script type="application/json" id="world-bootstrap"></script>"#;

pub(crate) fn index(preview: Option<String>) -> Response {
    let Some(bytes) = assets::dist_bytes("index.html") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(page) = preview.and_then(|json| {
        let text = std::str::from_utf8(&bytes).ok()?;
        with_preview(text, &json)
    }) else {
        return match bytes {
            Cow::Borrowed(slice) => body(slice, HTML),
            Cow::Owned(vec) => body(vec, HTML),
        };
    };
    body(page, HTML)
}

/// JSON has `<` only inside strings, where `<` means the same, so the snapshot can never close the tag.
fn with_preview(page: &str, json: &str) -> Option<String> {
    page.contains(SLOT).then(|| {
        let filled = format!(
            r#"<script type="application/json" id="world-bootstrap">{}</script>"#,
            json.replace('<', "\\u003c")
        );
        page.replacen(SLOT, &filled, 1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snapshot_fills_the_slot_and_cannot_close_the_script() {
        let page = format!("<head>{SLOT}</head><body></body>");
        let filled = with_preview(
            &page,
            r#"{"factories":[{"factory":"</script><script>alert(1)</script>"}]}"#,
        )
        .unwrap();
        assert_eq!(filled.matches("</script>").count(), 1);
        assert!(filled.contains(
            r#"{"factories":[{"factory":"\u003c/script>\u003cscript>alert(1)\u003c/script>"}]}"#
        ));
        let json = &filled[filled.find('{').unwrap()..filled.rfind("</script>").unwrap()];
        let parsed: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(
            parsed["factories"][0]["factory"],
            "</script><script>alert(1)</script>"
        );
    }

    #[test]
    fn a_page_without_the_slot_is_left_alone() {
        assert!(with_preview("<html></html>", "{}").is_none());
    }
}
