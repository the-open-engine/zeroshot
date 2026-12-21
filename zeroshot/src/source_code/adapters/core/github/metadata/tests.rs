use super::*;

#[test]
fn creates_and_replaces_generated_section() {
    let original = generated_body("Original description.").unwrap();
    assert_eq!(
        refresh_generated_body(Some(&original), "Updated description.").unwrap(),
        generated_body("Updated description.").unwrap()
    );
    assert_eq!(
        refresh_generated_body(None, "New description.").unwrap(),
        generated_body("New description.").unwrap()
    );
}

#[test]
fn preserves_human_text_outside_generated_section() {
    let current = format!(
        "Human preface.\n\n{}\n\nHuman notes.",
        generated_body("Old description.").unwrap()
    );
    assert_eq!(
        refresh_generated_body(Some(&current), "New description.").unwrap(),
        format!(
            "Human preface.\n\n{}\n\nHuman notes.",
            generated_body("New description.").unwrap()
        )
    );
}

#[test]
fn appends_section_to_unmanaged_body() {
    assert_eq!(
        refresh_generated_body(Some("Human-authored body."), "Generated description.").unwrap(),
        format!(
            "Human-authored body.\n\n{}",
            generated_body("Generated description.").unwrap()
        )
    );
}

#[test]
fn rejects_missing_duplicate_or_misordered_markers() {
    for (markers, reason) in [
        (GENERATED_BODY_START.to_owned(), "end marker is missing"),
        (GENERATED_BODY_END.to_owned(), "start marker is missing"),
        (
            format!("{GENERATED_BODY_START}\n{GENERATED_BODY_START}\n{GENERATED_BODY_END}"),
            "start marker is duplicated",
        ),
        (
            format!("{GENERATED_BODY_START}\n{GENERATED_BODY_END}\n{GENERATED_BODY_END}"),
            "end marker is duplicated",
        ),
        (
            format!("{GENERATED_BODY_END}\n{GENERATED_BODY_START}"),
            "end marker precedes the start marker",
        ),
    ] {
        let body = format!("test-token\u{1b}[31m{}\n{markers}", "λ🦀".repeat(20_000));
        let error = refresh_generated_body(Some(&body), "Description.").unwrap_err();
        let text = format!("{error}\n{error:?}");
        assert!(text.contains("GitHub refresh PR"), "{text}");
        assert!(text.contains(reason), "{text}");
        assert!(!text.contains("test-token"));
        assert!(!text.contains('\u{1b}'));
        assert!(text.len() < 1024);
        assert!(!error.retryable_operation());
        assert!(!error.retryable_review_sync());
        assert!(!error.authentication_failed());
        assert!(!error.cleanup_unconfirmed());
        assert!(!matches!(
            error,
            SourceDeliveryError::Identity(_) | SourceDeliveryError::Repairable(_)
        ));
    }
}

#[test]
fn rejects_reserved_markers_in_generated_descriptions() {
    for description in [
        format!("Text before {GENERATED_BODY_START}"),
        format!("{GENERATED_BODY_END} text after"),
    ] {
        let error = generated_body(&description).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("GitHub build PR body: generated description is invalid")
        );
        assert!(refresh_generated_body(None, &description).is_err());
    }
}
