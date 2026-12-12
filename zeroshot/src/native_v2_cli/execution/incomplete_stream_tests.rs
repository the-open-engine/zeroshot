use super::*;

#[test]
fn unavailable_history_is_an_error_even_before_the_first_event() {
    for mut cursor in [None, Some(Cursor::new("v2:3"))] {
        let before = cursor.clone();
        let mut output = Vec::new();
        let result = write_durable_event(
            DurableItem::Closed(SubscriptionCloseReason::SourceUnavailable),
            &mut cursor,
            &mut output,
        );
        assert!(
            matches!(result, Err(NativeV2CliError::Protocol(message)) if message.contains("incomplete"))
        );
        assert_eq!(cursor, before);
        assert!(output.is_empty());
    }
}

#[test]
fn rewind_requires_a_reload_instead_of_retrying_the_old_cursor() {
    let mut cursor = Some(Cursor::new("observed-suffix"));
    let mut output = Vec::new();
    let error = write_durable_event(
        DurableItem::Closed(SubscriptionCloseReason::HistoryReset),
        &mut cursor,
        &mut output,
    )
    .unwrap_err();
    assert!(matches!(error, NativeV2CliError::HistoryReset));
    let diagnostic = serde_json::to_value(error.diagnostic()).unwrap();
    assert_eq!(diagnostic["kind"], "history_reset");
    assert_eq!(diagnostic["code"], "history.reset");
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("without --after")
    );
    assert_eq!(cursor, Some(Cursor::new("observed-suffix")));
    assert!(output.is_empty());
}
