use super::*;

#[test]
fn strict_selection_and_stable_wire() {
    let value: DeclaredMcp =
        serde_json::from_str(r#"{"linear":["write","read"],"logs":"*"}"#).unwrap();
    assert_eq!(
        serde_json::to_value(&value).unwrap(),
        serde_json::json!({"linear":["read","write"],"logs":"*"})
    );
    for bad in [
        r#"{"x":[]}"#,
        r#"{"x":["*"]}"#,
        r#"{"x":["read","read"]}"#,
        r#"{"x":"all"}"#,
        r#"{"x":["a b"]}"#,
        r#"{"x":"*","x":["read"]}"#,
        r#"{"x":{"url":"secret"}}"#,
    ] {
        assert!(serde_json::from_str::<DeclaredMcp>(bad).is_err(), "{bad}");
    }
    let entries = (0..65).map(|i| (ConnectionKey::new(format!("s{i}")).unwrap(), McpTools::ALL));
    assert!(DeclaredMcp::new(entries.clone().take(64)).is_ok());
    assert!(DeclaredMcp::new(entries).is_err());
}
