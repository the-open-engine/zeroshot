use super::RetryHint;

#[test]
fn only_standard_transient_http_failures_are_retried_by_default() {
    for status in [408, 500, 502, 503, 504] {
        assert_eq!(RetryHint::from_http(status), RetryHint::Transient);
    }
    assert_eq!(RetryHint::from_http(429), RetryHint::Throttled);
    for status in [400, 401, 402, 403, 404, 413, 422, 501, 529] {
        assert_eq!(RetryHint::from_http(status), RetryHint::Permanent);
    }
}
