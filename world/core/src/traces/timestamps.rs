//! Factory rows and transcripts can contain basic ISO dates and naive local timestamps.
use crate::cache_io;
use serde_json::Value;
use time::format_description::well_known::Iso8601;
use time::{Date, OffsetDateTime, PrimitiveDateTime};

pub(crate) fn parse_time(raw: Option<&str>) -> Option<OffsetDateTime> {
    let text = raw?;
    if let Some(dt) = cache_io::parse_time(Some(text)) {
        return Some(dt);
    }
    let iso = text.replacen(' ', "T", 1);
    OffsetDateTime::parse(&iso, &Iso8601::DEFAULT)
        .ok()
        .or_else(|| {
            PrimitiveDateTime::parse(&iso, &Iso8601::DEFAULT)
                .ok()
                .map(PrimitiveDateTime::assume_utc)
        })
        .or_else(|| {
            Date::parse(&iso, &Iso8601::DEFAULT)
                .ok()
                .map(|d| d.midnight().assume_utc())
        })
}

pub(crate) fn parse_ms(value: &Value) -> Option<i64> {
    if value.is_number() {
        return cache_io::parse_ms(value);
    }
    parse_time(value.as_str()).map(|dt| (dt.unix_timestamp_nanos() / 1_000_000) as i64)
}
