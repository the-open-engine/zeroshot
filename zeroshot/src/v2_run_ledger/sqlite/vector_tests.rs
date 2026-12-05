use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

#[test]
fn vector_cursor_lookup_uses_the_per_run_index() {
    let connection = Connection::open_in_memory().assert_value();
    connection.execute_batch(SCHEMA).assert_value();
    let query = format!("EXPLAIN QUERY PLAN {VECTOR_CURSOR_QUERY}");
    let mut statement = connection.prepare(&query).assert_value();
    let plan = statement
        .query_map(["run", "entry"], |row| row.get::<_, String>(3))
        .assert_value()
        .map(|row| row.assert_value())
        .collect::<Vec<_>>();
    assert!(
        plan.iter().any(
            |line| line.contains("SEARCH v2_run_events USING INDEX v2_run_vector_ids")
                && line.contains("<expr>=?")
        ),
        "{plan:?}"
    );
}

#[test]
fn owned_continuation_lookup_seeks_only_the_receipt_index() {
    let connection = Connection::open_in_memory().assert_value();
    connection.execute_batch(SCHEMA).assert_value();
    let plan = query_plan(&connection, continuation::QUERY, ["run"]);
    assert!(
        plan.iter()
            .any(|line| line.contains("SEARCH v2_run_events USING INDEX v2_run_continuations")),
        "{plan:?}"
    );
}

#[test]
fn steer_status_lookup_seeks_steering_index_without_scanning_other_events() {
    let connection = Connection::open_in_memory().assert_value();
    connection.execute_batch(SCHEMA).assert_value();
    let plan = query_plan(&connection, steering::QUERY, params!["run", 0, 4096]);
    assert!(
        plan.iter().any(
            |line| line.contains("SEARCH v2_run_events USING INDEX v2_run_steering")
                && line.contains("sequence>?")
        ),
        "{plan:?}"
    );
}

fn query_plan(connection: &Connection, query: &str, params: impl rusqlite::Params) -> Vec<String> {
    connection
        .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
        .assert_value()
        .query_map(params, |row| row.get(3))
        .assert_value()
        .map(|row| row.assert_value())
        .collect()
}
