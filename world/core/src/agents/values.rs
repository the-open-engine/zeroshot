pub(super) use crate::traces::records::{array, cut, display_or_empty, extend, first, string, truth};
use serde_json::{Value, json};
pub(crate) fn compact(s: &str, limit: usize) -> String {
    cut(&s.split_whitespace().collect::<Vec<_>>().join(" "), limit)
}

pub(crate) fn clean(record: &Value) -> Value {
    let mut copy = record.clone();
    if let Some(map) = copy.as_object_mut() {
        map.retain(|k, _| !k.starts_with('_'));
    }
    copy
}

pub(crate) fn tail(items: &Value, n: usize) -> Value {
    let items = array(items);
    json!(&items[items.len().saturating_sub(n)..])
}
