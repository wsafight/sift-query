//! Public HTTP error and diagnostic surface: status codes, reason categories,
//! and the guarantee that internal details never leak into opt-in diagnostics.

use sift_query_core::{ParamError, PlanError};
use sift_query_sqlx::web::public_error_diagnostic;
use sift_query_sqlx::{
    DecodeError, PgSearchError, TimeoutStage, public_error,
};

#[test]
fn error_variants_map_to_stable_status_and_code_pairs() {
    let cases: Vec<(PgSearchError, u16, &str)> = vec![
        (
            PgSearchError::Param(ParamError::QueryTooLong),
            413,
            "query_too_long",
        ),
        (
            PgSearchError::Param(ParamError::UnknownField("name".to_owned())),
            400,
            "invalid_query",
        ),
        (
            PgSearchError::Plan(PlanError::Param(ParamError::QueryTooLong)),
            413,
            "query_too_long",
        ),
        (
            PgSearchError::Plan(PlanError::Param(ParamError::ProjectionNotAllowed)),
            400,
            "invalid_query",
        ),
        (
            PgSearchError::Timeout(TimeoutStage::ClusterQuery),
            504,
            "query_timeout",
        ),
        (
            PgSearchError::ScanLimitExceeded { max_rows: 10 },
            413,
            "scan_limit_exceeded",
        ),
        (PgSearchError::ScanQueueFull, 503, "service_unavailable"),
        (
            PgSearchError::Decode(DecodeError {
                column: "id".to_owned(),
                reason: "bad".to_owned(),
            }),
            500,
            "query_failed",
        ),
        (PgSearchError::ParallelGateClosed, 500, "query_failed"),
    ];
    for (error, status, code) in cases {
        let public = public_error(&error);
        assert_eq!(
            (public.status, public.code),
            (status, code),
            "{error:?}"
        );
    }
}

#[test]
fn public_error_bodies_contain_only_the_machine_code() {
    let sensitive = "user-secret-value";
    let error = PgSearchError::Decode(DecodeError {
        column: sensitive.to_owned(),
        reason: sensitive.to_owned(),
    });
    let body = public_error(&error).body();
    assert_eq!(body, "{\"error\":{\"code\":\"query_failed\"}}");
    assert!(!body.contains(sensitive));
}

#[test]
fn param_diagnostics_expose_reason_categories_not_details() {
    let error = PgSearchError::Param(ParamError::InvalidValue {
        field: "name".to_owned(),
        reason: "secret-internal-reason-detail".to_owned(),
    });
    let diagnostic = public_error_diagnostic(&error);
    assert_eq!(diagnostic.status, 400);
    assert_eq!(diagnostic.code, "invalid_query");
    assert_eq!(diagnostic.reason, "invalid_value");
    assert_eq!(diagnostic.field.as_deref(), Some("name"));
    // The reason category is static text; the internal detail never appears.
    assert!(!format!("{diagnostic:?}").contains("secret-internal-reason-detail"));
}

#[test]
fn wrong_arity_diagnostics_do_not_leak_operator_arity_internals() {
    let error = PgSearchError::Param(ParamError::WrongArity {
        field: "age".to_owned(),
        operator: "bt",
        expected: "2",
        actual: 3,
    });
    let diagnostic = public_error_diagnostic(&error);
    assert_eq!(diagnostic.reason, "wrong_arity");
    assert_eq!(diagnostic.field.as_deref(), Some("age"));
    assert!(!format!("{diagnostic:?}").contains("actual: 3"));
}

#[test]
fn plan_wrapped_param_errors_diagnose_identically_to_direct_ones() {
    let param = ParamError::NotFilterable("status".to_owned());
    let direct = public_error_diagnostic(&PgSearchError::Param(param.clone()));
    let wrapped = public_error_diagnostic(&PgSearchError::Plan(PlanError::Param(param)));
    assert_eq!(direct, wrapped);
    assert_eq!(direct.reason, "not_filterable");
}

#[test]
fn non_param_errors_fall_back_to_the_public_code_as_reason() {
    for error in [
        PgSearchError::Timeout(TimeoutStage::Export),
        PgSearchError::ScanQueueFull,
        PgSearchError::ParallelGateClosed,
    ] {
        let diagnostic = public_error_diagnostic(&error);
        let public = public_error(&error);
        assert_eq!(diagnostic.status, public.status);
        assert_eq!(diagnostic.code, public.code);
        assert_eq!(diagnostic.reason, public.code);
        assert_eq!(diagnostic.field, None);
    }
}

#[test]
fn every_param_error_variant_maps_to_a_reason_category() {
    // A representative sweep across the enum; each must produce a non-generic
    // reason for the variants that have one.
    let specific = vec![
        (ParamError::QueryTooLong, "query_too_long"),
        (ParamError::InvalidEncoding, "invalid_encoding"),
        (ParamError::InvalidName("x".to_owned()), "invalid_name"),
        (
            ParamError::UnknownParameter("x".to_owned()),
            "unknown_parameter",
        ),
        (ParamError::UnknownField("x".to_owned()), "unknown_field"),
        (
            ParamError::DuplicateParameter("x".to_owned()),
            "duplicate_parameter",
        ),
        (
            ParamError::ConflictingParameters("x".to_owned()),
            "conflicting_parameters",
        ),
        (
            ParamError::NonContiguousIndex {
                field: "x".to_owned(),
                expected: 1,
            },
            "non_contiguous_index",
        ),
        (ParamError::NotSortable("x".to_owned()), "not_sortable"),
        (ParamError::NotSelectable("x".to_owned()), "not_selectable"),
        (
            ParamError::FieldAccessDenied("x".to_owned()),
            "field_access_denied",
        ),
        (
            ParamError::IgnoreCaseNotAllowed("x".to_owned()),
            "ignore_case_not_allowed",
        ),
        (ParamError::ProjectionNotAllowed, "projection_not_allowed"),
        (ParamError::EmptyProjection, "empty_projection"),
        (
            ParamError::PagingOutOfRange("x".to_owned()),
            "paging_out_of_range",
        ),
        (ParamError::PagingNotAllowed, "paging_not_allowed"),
        (
            ParamError::InvalidGroupExpr("x".to_owned()),
            "invalid_group_expression",
        ),
        (ParamError::UndefinedGroup("x".to_owned()), "undefined_group"),
        (ParamError::UnusedGroup("x".to_owned()), "unused_group"),
        (ParamError::MixedPredicatePhase, "mixed_predicate_phase"),
        (ParamError::UnstablePagination, "unstable_pagination"),
        (
            ParamError::DistinctOrderNotProjected("x".to_owned()),
            "distinct_order_not_projected",
        ),
        (ParamError::TooComplex("x"), "too_complex"),
    ];
    for (param, reason) in specific {
        let diagnostic = public_error_diagnostic(&PgSearchError::Param(param));
        assert_eq!(diagnostic.reason, reason, "expected {reason}");
    }
}

#[test]
fn unknown_field_diagnostics_echo_only_the_field_name_not_values() {
    // UnknownField carries a user-provided name; the diagnostic exposes it as
    // the field handle but never any query value text.
    let error = PgSearchError::Param(ParamError::UnknownField("sneaky".to_owned()));
    let diagnostic = public_error_diagnostic(&error);
    assert_eq!(diagnostic.reason, "unknown_field");
    assert_eq!(diagnostic.field.as_deref(), Some("sneaky"));
}
