use super::*;

#[test]
fn request_transport_rules_preserve_ordered_parameters() {
    let limits = QueryLimits::default();
    let get = SearchParams::parse_request("GET", Some("id=1&id=2"), None, &[], &limits).unwrap();
    assert_eq!(get.raw().entries().len(), 2);
    let post = SearchParams::parse_request(
        "POST",
        None,
        Some("application/x-www-form-urlencoded; charset=utf-8"),
        b"id=3",
        &limits,
    )
    .unwrap();
    assert_eq!(post.raw().entries().len(), 1);
    assert_eq!(
        SearchParams::parse_request(
            "POST",
            Some("id=1"),
            Some("application/x-www-form-urlencoded"),
            b"",
            &limits
        )
        .unwrap_err()
        .0
        .code,
        "conflicting_query_body"
    );
}

#[test]
fn public_errors_are_low_sensitivity() {
    let error = SearchError::ScanLimitExceeded { max_rows: 4 };
    assert_eq!(public_error(&error).code, "scan_limit_exceeded");
    assert!(!WebError::from(error).0.body().contains('4'));
    let label_timeout = SearchError::Extension(crate::ExtensionError::LabelTimeout);
    let mapped = public_error(&label_timeout);
    assert_eq!(mapped.status, 504);
    assert_eq!(mapped.code, "query_timeout");
    let queue_full = SearchError::ScanQueueFull;
    let mapped = public_error(&queue_full);
    assert_eq!(mapped.status, 503);
    assert_eq!(mapped.code, "service_unavailable");
    let diagnostic = public_error_diagnostic(&SearchError::Param(ParamError::InvalidValue {
        field: "age".to_owned(),
        reason: "secret raw value 12345".to_owned(),
    }));
    assert_eq!(diagnostic.status, 400);
    assert_eq!(diagnostic.code, "invalid_query");
    assert_eq!(diagnostic.reason, "invalid_value");
    assert_eq!(diagnostic.field.as_deref(), Some("age"));
}

#[tokio::test]
async fn chunked_bodies_are_bounded_and_pending_readers_expire() {
    let config = SearchParamConfig::default()
        .with_limits(QueryLimits::default().with_max_raw_query_bytes(3))
        .with_body_timeout(Duration::from_millis(5));
    let chunks = futures_util::stream::iter([Ok::<_, ()>(b"id".as_slice()), Ok(b"=1".as_slice())]);
    assert_eq!(
        read_body(chunks, &config).await.unwrap_err().0.code,
        "query_body_too_large"
    );
    let pending = futures_util::stream::pending::<Result<Vec<u8>, ()>>();
    assert_eq!(
        read_body(pending, &config).await.unwrap_err().0.code,
        "query_body_timeout"
    );
}
