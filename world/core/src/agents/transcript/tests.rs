use super::*;
#[test]
fn conversation_titles_come_from_the_summaries_store() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("conversation_summaries.db");
    let mut d = crate::agents::harnesses::registry(&tmp.path().join("config"))
        .get("antigravity")
        .unwrap()
        .clone();
    d.transcript.titles = db.to_string_lossy().into_owned();
    let conversation_titles =
        |d: &crate::agents::harnesses::Descriptor| conversation_titles(tmp.path(), d);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '');
         INSERT INTO conversation_summaries VALUES ('conv-1234', '  Village critique  ');
         INSERT INTO conversation_summaries VALUES ('conv-empty', '');",
    )
    .unwrap();
    assert_eq!(
        conversation_titles(&d).get("conv-1234").map(String::as_str),
        Some("Village critique")
    );
    assert!(!conversation_titles(&d).contains_key("conv-empty"));
    conn.execute(
        "UPDATE conversation_summaries SET title='Village critique, revised and longer' WHERE conversation_id='conv-1234'",
        [],
    )
    .unwrap();
    drop(conn);
    assert_eq!(
        conversation_titles(&d).get("conv-1234").map(String::as_str),
        Some("Village critique, revised and longer")
    );
    d.transcript.titles = "missing.db".into();
    assert!(conversation_titles(&d).is_empty());
}
