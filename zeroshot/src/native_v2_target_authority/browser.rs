//! Shared browser boundary for standalone read/write JSON RPCs, with or without the UI.
pub(crate) fn accepts_same_origin_headers<'a>(
    origin: &str,
    authority: &str,
    header: impl Fn(&str) -> Result<Option<&'a str>, ()>,
) -> bool {
    header("host") == Ok(Some(authority))
        && header("origin").is_ok_and(|value| value.is_none_or(|value| value == origin))
        && header("sec-fetch-site")
            .is_ok_and(|value| matches!(value, None | Some("same-origin" | "none")))
}
