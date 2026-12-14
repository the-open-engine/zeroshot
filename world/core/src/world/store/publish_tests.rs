use super::*;

// Fails if a contract-breaking snapshot is served (raw or blank) instead of the last good map.
// SSE sends the same cached body, and the CLI `--json` path passes the same publish gate.
#[test]
fn a_snapshot_breaking_the_contract_keeps_the_last_good_map() {
    let store = WorldStore::new(Arc::new(Vec::new), false, None);
    let mut data = snapshot::empty_snapshot(None);
    store.replace(data.clone());
    let good = store.get();
    data["expeditions"] = json!("not a list");
    store.replace(data);
    assert_eq!(store.get(), good);
}
