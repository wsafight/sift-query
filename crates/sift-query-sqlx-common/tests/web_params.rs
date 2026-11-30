extern crate sift_query_core as sift_query;

use sift_query::{ParamError, QueryLimits};
use sift_query_sqlx_common::SearchError;
use sift_query_sqlx_common::web::{
    QueryParams, SearchParams, param_diagnostic, public_error, public_error_diagnostic,
};

fn limits() -> QueryLimits {
    QueryLimits::default()
}

#[test]
fn validate_request_method_matrix() {
    assert!(SearchParams::validate_request("GET", None, None).is_ok());
    assert!(SearchParams::validate_request("GET", Some("id=1"), None).is_ok());
    for method in ["PUT", "DELETE", "get", "PATCH", ""] {
        let error = SearchParams::validate_request(method, None, None).unwrap_err();
        assert_eq!(error.0.status, 405, "{method}");
        assert_eq!(error.0.code, "query_method_not_allowed");
    }
}

#[test]
fn post_requires_form_content_type_and_no_query_string() {
    // A non-empty query string on a POST is a conflict.
    let conflict = SearchParams::validate_request(
        "POST",
        Some("id=1"),
        Some("application/x-www-form-urlencoded"),
    )
    .unwrap_err();
    assert_eq!(conflict.0.status, 400);
    assert_eq!(conflict.0.code, "conflicting_query_body");
    // An explicitly empty query string is not a conflict.
    assert!(
        SearchParams::validate_request("POST", Some(""), Some("application/x-www-form-urlencoded"))
            .is_ok()
    );

    // Content type acceptance matrix.
    assert!(
        SearchParams::validate_request("POST", None, Some("application/x-www-form-urlencoded"))
            .is_ok()
    );
    assert!(
        SearchParams::validate_request("POST", None, Some("APPLICATION/X-WWW-FORM-URLENCODED"))
            .is_ok(),
        "case-insensitive"
    );
    assert!(
        SearchParams::validate_request(
            "POST",
            None,
            Some("application/x-www-form-urlencoded; charset=utf-8")
        )
        .is_ok()
    );
    assert!(
        SearchParams::validate_request(
            "POST",
            None,
            Some("application/x-www-form-urlencoded;charset=UTF-8")
        )
        .is_ok(),
        "case-insensitive utf-8"
    );
    assert!(
        SearchParams::validate_request(
            "POST",
            None,
            Some("application/x-www-form-urlencoded; charset=\"utf-8\"")
        )
        .is_ok(),
        "quoted charset"
    );
    for bad in [
        None,
        Some(""),
        Some("application/json"),
        Some("text/plain"),
        Some("application/x-www-form-urlencoded; charset=utf-16"),
        Some("application/x-www-form-urlencoded; boundary=abc"),
        Some("application/x-www-form-urlencoded; charset=utf-8; extra=1"),
    ] {
        let error = SearchParams::validate_request("POST", None, bad).unwrap_err();
        assert_eq!(error.0.status, 415, "{bad:?}");
        assert_eq!(error.0.code, "unsupported_query_media_type");
    }
}

#[test]
fn parse_request_get_uses_the_query_string_and_ignores_body() {
    let parsed =
        SearchParams::parse_request("GET", Some("id=1"), None, b"garbage", &limits()).unwrap();
    assert_eq!(parsed.raw().entries().len(), 1);
    // GET without a query string is an empty parameter set, not an error.
    let empty = SearchParams::parse_request("GET", None, None, &[], &limits()).unwrap();
    assert_eq!(empty.raw().entries(), []);
}

#[test]
fn parse_request_post_rejects_oversized_and_non_utf8_bodies() {
    let mut tight = limits();
    tight.max_raw_query_bytes = 3;
    let too_big = SearchParams::parse_request(
        "POST",
        None,
        Some("application/x-www-form-urlencoded"),
        b"id=1",
        &tight,
    )
    .unwrap_err();
    assert_eq!(too_big.0.status, 413);
    assert_eq!(too_big.0.code, "query_body_too_large");

    let invalid_utf8 = SearchParams::parse_request(
        "POST",
        None,
        Some("application/x-www-form-urlencoded"),
        &[0xff, 0xfe],
        &limits(),
    )
    .unwrap_err();
    assert_eq!(invalid_utf8.0.status, 400);
    assert_eq!(invalid_utf8.0.code, "invalid_query");

    let ok = SearchParams::parse_request(
        "POST",
        None,
        Some("application/x-www-form-urlencoded"),
        b"id=1&name=al",
        &limits(),
    )
    .unwrap();
    assert_eq!(ok.raw().entries().len(), 2);
}

#[test]
fn query_params_parse_wraps_raw_params() {
    let parsed = QueryParams::parse(Some("id=1")).unwrap();
    assert_eq!(parsed.raw().entries().len(), 1);
    let empty = QueryParams::parse(None).unwrap();
    assert_eq!(empty.raw().entries(), []);
}

#[test]
fn public_error_maps_transport_semantics() {
    let too_long = public_error(&SearchError::Param(ParamError::QueryTooLong));
    assert_eq!((too_long.status, too_long.code), (413, "query_too_long"));

    let invalid = public_error(&SearchError::Param(ParamError::UnstablePagination));
    assert_eq!((invalid.status, invalid.code), (400, "invalid_query"));

    let timeout = public_error(&SearchError::Timeout(
        sift_query_sqlx_common::TimeoutStage::ListQuery,
    ));
    assert_eq!((timeout.status, timeout.code), (504, "query_timeout"));

    let scan = public_error(&SearchError::ScanLimitExceeded { max_rows: 100 });
    assert_eq!((scan.status, scan.code), (413, "scan_limit_exceeded"));

    let queue = public_error(&SearchError::ScanQueueFull);
    assert_eq!((queue.status, queue.code), (503, "service_unavailable"));

    let bind = public_error(&SearchError::Bind("opaque".to_owned()));
    assert_eq!((bind.status, bind.code), (500, "query_failed"));

    let decode = public_error(&SearchError::Decode {
        column: "secret_column".to_owned(),
        reason: "secret value".to_owned(),
    });
    assert_eq!(decode.status, 500);
    // Error bodies must never echo internal detail.
    let body = decode.body();
    assert_eq!(body, "{\"error\":{\"code\":\"query_failed\"}}");
    assert!(!body.contains("secret"));
}

#[test]
fn web_error_display_and_body_are_low_sensitivity() {
    use sift_query_sqlx_common::web::WebError;
    let error = WebError::from(SearchError::ScanLimitExceeded { max_rows: 42 });
    assert_eq!(error.to_string(), "scan_limit_exceeded");
    let body = error.0.body();
    assert!(!body.contains("42"), "row budgets must not leak: {body}");
}

#[test]
fn param_diagnostic_exposes_category_and_public_field_only() {
    let diagnostic = param_diagnostic(&ParamError::UnknownField("customerName".to_owned()));
    assert_eq!(diagnostic.reason, "unknown_field");
    assert_eq!(diagnostic.field.as_deref(), Some("customerName"));
    assert_eq!(diagnostic.status, 400);
    assert_eq!(diagnostic.code, "invalid_query");

    // InvalidValue carries a potentially sensitive raw reason; only the field
    // name and category may be exposed.
    let diagnostic = param_diagnostic(&ParamError::InvalidValue {
        field: "age".to_owned(),
        reason: "the raw input was 'drop table users'".to_owned(),
    });
    assert_eq!(diagnostic.reason, "invalid_value");
    assert_eq!(diagnostic.field.as_deref(), Some("age"));

    let diagnostic = param_diagnostic(&ParamError::QueryTooLong);
    assert_eq!(diagnostic.status, 413);
    assert_eq!(diagnostic.code, "query_too_long");
    assert_eq!(diagnostic.reason, "query_too_long");
    assert!(diagnostic.field.is_none());

    // Non-field errors carry no field.
    for error in [
        ParamError::InvalidEncoding,
        ParamError::PagingNotAllowed,
        ParamError::UnstablePagination,
        ParamError::ProjectionNotAllowed,
    ] {
        assert!(param_diagnostic(&error).field.is_none(), "{error:?}");
    }
    assert_eq!(
        param_diagnostic(&ParamError::PagingNotAllowed).reason,
        "paging_not_allowed"
    );
    assert_eq!(
        param_diagnostic(&ParamError::UnstablePagination).reason,
        "unstable_pagination"
    );
}

#[test]
fn public_error_diagnostic_unwraps_nested_param_errors() {
    let nested = SearchError::Plan(sift_query::PlanError::Param(ParamError::NotSortable(
        "name".to_owned(),
    )));
    let diagnostic = public_error_diagnostic(&nested);
    assert_eq!(diagnostic.reason, "not_sortable");
    assert_eq!(diagnostic.field.as_deref(), Some("name"));

    // Non-param search errors fall back to the generic public code.
    let diagnostic = public_error_diagnostic(&SearchError::ScanQueueFull);
    assert_eq!(diagnostic.status, 503);
    assert_eq!(diagnostic.reason, "service_unavailable");
    assert!(diagnostic.field.is_none());
}

#[test]
fn search_param_config_builders_override_individual_fields() {
    use sift_query_sqlx_common::web::SearchParamConfig;
    use std::time::Duration;

    let limits = sift_query::QueryLimits::default().with_max_raw_query_bytes(128);
    let config = SearchParamConfig::default()
        .with_limits(limits.clone())
        .with_body_timeout(Duration::from_millis(250));
    assert_eq!(config.limits, limits);
    assert_eq!(config.body_timeout, Duration::from_millis(250));
}
