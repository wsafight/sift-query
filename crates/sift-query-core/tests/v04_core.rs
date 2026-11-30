use sift_query_core::{
    BucketEntry, CursorCodec, CursorDirection, CursorValue, FieldId, FieldRef, NullOrder, OrderBy,
    ParamError, ParamParser, QueryBuilder, QueryPlan, QueryPolicy, QueryTarget, RawParams,
    ScalarKind, ScalarValue, ServerScope, SortOrder, TimeBucketRequest, TimeBucketUnit,
};

mod support;
use support::RichEntity;

fn id_field() -> FieldRef<RichEntity, i64, ScalarKind> {
    FieldRef::new(FieldId(0))
}

#[test]
fn cursor_v2_binds_direction_and_filter_fingerprint() {
    let codec = CursorCodec::new(b"01234567890123456789012345678901").unwrap();
    let order = [OrderBy {
        field: FieldId(0),
        direction: SortOrder::Asc,
        nulls: NullOrder::Last,
    }];
    let policy = QueryPolicy::default().with_cursor_codec(codec.clone());
    let parser = ParamParser::new(&policy).unwrap();

    let q1 = parser
        .parse::<RichEntity>(&RawParams::parse("id=10&id-op=gt&cursor=&size=5").unwrap())
        .unwrap();
    let fp1 = q1.filter_fingerprint();

    let token = codec
        .encode_with_options::<RichEntity>(
            &order,
            &[CursorValue::Scalar(ScalarValue::I64(15))],
            CursorDirection::Backward,
            Some(fp1),
        )
        .unwrap();

    // Same filter succeeds and preserves Backward direction
    let raw_same = RawParams::parse(&format!("id=10&id-op=gt&cursor={token}&size=5")).unwrap();
    let q_same = parser.parse::<RichEntity>(&raw_same).unwrap();
    let plan = QueryPlan::new(
        &q_same,
        &ServerScope::unrestricted(),
        QueryTarget::TypedPage,
    )
    .unwrap();
    assert!(plan.is_backward_cursor());
    assert_eq!(plan.effective_order()[0].direction, SortOrder::Desc);
    assert_eq!(plan.effective_order()[0].nulls, NullOrder::First);

    // Changed filter is rejected before hitting the database
    let raw_diff = RawParams::parse(&format!("id=20&id-op=gt&cursor={token}&size=5")).unwrap();
    let err = parser.parse::<RichEntity>(&raw_diff).unwrap_err();
    assert!(matches!(err, ParamError::InvalidValue { ref field, .. } if field == "cursor"));

    // Programmatic QueryBuilder also enforces filter fingerprint during planning
    let decoded = codec.decode::<RichEntity>(&token, &order).unwrap();
    assert_eq!(decoded.direction(), CursorDirection::Backward);
    assert_eq!(decoded.filter_fingerprint(), Some(fp1));
    let mismatched = QueryBuilder::<RichEntity>::new(&policy)
        .gt(id_field(), 99_i64)
        .cursor(decoded, 5)
        .build()
        .unwrap();
    assert!(
        QueryPlan::new(
            &mismatched,
            &ServerScope::unrestricted(),
            QueryTarget::TypedPage
        )
        .is_err()
    );
}

#[test]
fn cursor_v1_tokens_remain_decodable_without_filter_binding() {
    let codec = CursorCodec::new(b"01234567890123456789012345678901").unwrap();
    let order = [OrderBy {
        field: FieldId(0),
        direction: SortOrder::Asc,
        nulls: NullOrder::Last,
    }];
    let token = codec
        .encode::<RichEntity>(&order, &[CursorValue::Scalar(ScalarValue::I64(42))])
        .unwrap();
    let decoded = codec
        .decode_with_filter::<RichEntity>(&token, &order, Some(12345))
        .unwrap();
    assert_eq!(decoded.direction(), CursorDirection::Forward);
    assert_eq!(decoded.filter_fingerprint(), None);
}

#[cfg(feature = "chrono")]
#[test]
fn time_bucket_fill_missing_fills_gaps_and_preserves_null() {
    let start = chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let end = chrono::NaiveDate::from_ymd_opt(2026, 1, 4)
        .unwrap()
        .and_hms_opt(12, 30, 0)
        .unwrap();
    let req = TimeBucketRequest::new(id_field(), TimeBucketUnit::Day, "UTC")
        .unwrap()
        .with_fill_missing(start, end)
        .unwrap();

    let filled = req.apply_fill_missing(vec![
        BucketEntry::new("2026-01-01 00:00:00".to_owned(), 3),
        BucketEntry::new("2026-01-03 00:00:00".to_owned(), 7),
        BucketEntry::new("null".to_owned(), 2),
    ]);
    assert_eq!(
        filled,
        vec![
            BucketEntry::new("2026-01-01 00:00:00".to_owned(), 3),
            BucketEntry::new("2026-01-02 00:00:00".to_owned(), 0),
            BucketEntry::new("2026-01-03 00:00:00".to_owned(), 7),
            BucketEntry::new("2026-01-04 00:00:00".to_owned(), 0),
            BucketEntry::new("null".to_owned(), 2),
        ]
    );

    // Inverted range rejected
    assert!(
        TimeBucketRequest::new(id_field(), TimeBucketUnit::Day, "UTC")
            .unwrap()
            .with_fill_missing(end, start)
            .is_err()
    );
    // Excessive range (> 1000 buckets) rejected
    let far_end = chrono::NaiveDate::from_ymd_opt(2030, 1, 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    assert!(matches!(
        TimeBucketRequest::new(id_field(), TimeBucketUnit::Day, "UTC")
            .unwrap()
            .with_fill_missing(start, far_end),
        Err(ParamError::TooComplex(_))
    ));
}

#[cfg(feature = "aip160")]
#[test]
fn aip160_parses_boolean_logic_negation_and_enforces_budgets() {
    let policy = QueryPolicy::default();
    let query = sift_query_core::aip160::parse::<RichEntity>(
        r#"(id > 10 AND name:"alice \"x\"") OR -id = 5"#,
        &policy,
    )
    .unwrap();
    let plan =
        QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap();
    assert!(plan.row_predicate.root().is_some());

    // Implicit whitespace AND works
    let implicit =
        sift_query_core::aip160::parse::<RichEntity>("id >= 1 id <= 10", &policy).unwrap();
    assert!(implicit.predicate().root().is_some());

    // Empty input produces empty predicate
    let empty = sift_query_core::aip160::parse::<RichEntity>("   ", &policy).unwrap();
    assert!(empty.predicate().root().is_none());

    // Unknown field rejected
    assert!(sift_query_core::aip160::parse::<RichEntity>("unknown_col = 1", &policy).is_err());

    // Negated group rejected
    assert!(sift_query_core::aip160::parse::<RichEntity>("NOT (id = 1)", &policy).is_err());

    // Negated contains rejected
    assert!(sift_query_core::aip160::parse::<RichEntity>("NOT name:foo", &policy).is_err());

    // Unclosed quote rejected
    assert!(sift_query_core::aip160::parse::<RichEntity>(r#"name="unclosed"#, &policy).is_err());
}

#[cfg(feature = "utoipa")]
#[test]
fn utoipa_generates_parameters_and_request_body() {
    let policy = QueryPolicy::default();
    let params = sift_query_core::metadata::utoipa_parameters::<RichEntity>(&policy).unwrap();
    assert!(params.iter().any(|p| p.name == "id"));
    assert!(params.iter().any(|p| p.name == "id-op"));
    assert!(params.iter().any(|p| p.name == "cursor"));
    let body = sift_query_core::metadata::utoipa_request_body::<RichEntity>(&policy).unwrap();
    assert!(
        body.content
            .contains_key("application/x-www-form-urlencoded")
    );
}
