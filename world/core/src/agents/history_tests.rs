use super::*;

#[test]
fn generated_title_overrides_a_cached_descriptor_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let registry = crate::agents::harnesses::registry(dir.path());
    let descriptor = registry.get("antigravity").unwrap();
    let path = descriptor.transcript.session_path(dir.path(), "named", "");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{\"created_at\":\"2026-12-16T00:00:00Z\"}\n").unwrap();
    let db = descriptor
        .transcript
        .resolve(dir.path(), &descriptor.transcript.titles);
    let connection = rusqlite::Connection::open(db).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT);
             INSERT INTO conversation_summaries VALUES ('named', 'Generated name');",
        )
        .unwrap();
    let mut cache = SessionCache::open(&dir.path().join("cache"));
    for _ in 0..2 {
        let rows = sessions::collect(descriptor, dir.path(), 0.0, &mut cache, (&[], &[], true));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["title"], "Generated name");
    }
}
