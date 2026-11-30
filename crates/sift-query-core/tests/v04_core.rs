#[cfg(feature = "chrono")]
use sift_query_core::{BucketEntry, TimeBucketRequest, TimeBucketUnit};
use sift_query_core::{
    CursorCodec, CursorDirection, CursorValue, FieldId, FieldRef, NullOrder, OrderBy, ParamError,
    ParamParser, QueryBuilder, QueryPlan, QueryPolicy, QueryTarget, RawParams, ScalarKind,
    ScalarValue, ServerScope, SortOrder,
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
    assert!(params.iter().any(|p| p.name == "orderBy"));
    assert!(params.iter().any(|p| p.name == "gexpr"));
    let body = sift_query_core::metadata::utoipa_request_body::<RichEntity>(&policy).unwrap();
    assert!(
        body.content
            .contains_key("application/x-www-form-urlencoded")
    );

    // apply_to_operation appends without clobbering existing parameters
    let mut op = utoipa::openapi::path::OperationBuilder::new()
        .parameter(
            utoipa::openapi::path::ParameterBuilder::new()
                .name("X-Tenant-Id")
                .parameter_in(utoipa::openapi::path::ParameterIn::Header)
                .build(),
        )
        .build();
    sift_query_core::metadata::apply_to_operation::<RichEntity>(&mut op, &policy).unwrap();
    let all = op.parameters.expect("parameters populated");
    assert_eq!(all[0].name, "X-Tenant-Id");
    assert!(all.len() > params.len());
}

#[test]
fn cursor_v2_survives_key_rotation_and_rejects_tampering_and_wrong_order() {
    let old_key = [1_u8; 32];
    let new_key = [2_u8; 32];
    let old_codec = CursorCodec::new(old_key).unwrap();
    let rotated_codec = CursorCodec::with_keys(new_key, [old_key]).unwrap();

    let order = [OrderBy {
        field: FieldId(0),
        direction: SortOrder::Asc,
        nulls: NullOrder::Last,
    }];
    let token = old_codec
        .encode_with_options::<RichEntity>(
            &order,
            &[CursorValue::Scalar(ScalarValue::I64(77))],
            CursorDirection::Backward,
            Some(999_888_777),
        )
        .unwrap();

    // Rotated codec decodes old v2 token with direction and filter fingerprint intact
    let decoded = rotated_codec
        .decode_with_filter::<RichEntity>(&token, &order, Some(999_888_777))
        .unwrap();
    assert_eq!(decoded.direction(), CursorDirection::Backward);
    assert_eq!(decoded.filter_fingerprint(), Some(999_888_777));

    // Wrong filter fingerprint rejected even across key rotation
    assert!(
        rotated_codec
            .decode_with_filter::<RichEntity>(&token, &order, Some(111_222_333))
            .is_err()
    );

    // Wrong sort direction rejected
    let desc_order = [OrderBy {
        field: FieldId(0),
        direction: SortOrder::Desc,
        nulls: NullOrder::Last,
    }];
    assert!(
        rotated_codec
            .decode_with_filter::<RichEntity>(&token, &desc_order, Some(999_888_777))
            .is_err()
    );

    // Tampered token rejected
    let mut tampered = token.into_bytes();
    let last = tampered.len() - 1;
    tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
    let tampered = String::from_utf8(tampered).unwrap();
    assert!(
        rotated_codec
            .decode_with_filter::<RichEntity>(&tampered, &order, Some(999_888_777))
            .is_err()
    );
}

#[test]
fn filter_fingerprint_is_invariant_to_paging_and_sensitive_to_predicate_changes() {
    let policy = QueryPolicy::default();
    let parser = ParamParser::new(&policy).unwrap();

    let q_page1 = parser
        .parse::<RichEntity>(&RawParams::parse("id=10&id-op=gt&page=1&size=10").unwrap())
        .unwrap();
    let q_page2 = parser
        .parse::<RichEntity>(&RawParams::parse("id=10&id-op=gt&page=2&size=50").unwrap())
        .unwrap();
    assert_eq!(q_page1.filter_fingerprint(), q_page2.filter_fingerprint());

    let q_diff_op = parser
        .parse::<RichEntity>(&RawParams::parse("id=10&id-op=ge&page=1&size=10").unwrap())
        .unwrap();
    assert_ne!(q_page1.filter_fingerprint(), q_diff_op.filter_fingerprint());

    let q_diff_val = parser
        .parse::<RichEntity>(&RawParams::parse("id=11&id-op=gt&page=1&size=10").unwrap())
        .unwrap();
    assert_ne!(
        q_page1.filter_fingerprint(),
        q_diff_val.filter_fingerprint()
    );
}

#[cfg(feature = "chrono")]
#[test]
fn time_bucket_fill_missing_covers_hour_leap_day_week_month_and_exact_limit() {
    // Hour across midnight
    let h_start = chrono::NaiveDate::from_ymd_opt(2026, 3, 15)
        .unwrap()
        .and_hms_opt(23, 15, 0)
        .unwrap();
    let h_end = chrono::NaiveDate::from_ymd_opt(2026, 3, 16)
        .unwrap()
        .and_hms_opt(1, 45, 0)
        .unwrap();
    let h_req = TimeBucketRequest::new(id_field(), TimeBucketUnit::Hour, "UTC")
        .unwrap()
        .with_fill_missing(h_start, h_end)
        .unwrap();
    assert_eq!(
        h_req.apply_fill_missing(Vec::new()),
        vec![
            BucketEntry::new("2026-03-15 23:00:00".to_owned(), 0),
            BucketEntry::new("2026-03-16 00:00:00".to_owned(), 0),
            BucketEntry::new("2026-03-16 01:00:00".to_owned(), 0),
        ]
    );

    // Leap year Feb 28 -> Feb 29 -> Mar 1
    let leap_start = chrono::NaiveDate::from_ymd_opt(2024, 2, 28)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let leap_end = chrono::NaiveDate::from_ymd_opt(2024, 3, 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let leap_req = TimeBucketRequest::new(id_field(), TimeBucketUnit::Day, "UTC")
        .unwrap()
        .with_fill_missing(leap_start, leap_end)
        .unwrap();
    assert_eq!(
        leap_req.apply_fill_missing(vec![BucketEntry::new("2024-02-29 00:00:00".to_owned(), 5)]),
        vec![
            BucketEntry::new("2024-02-28 00:00:00".to_owned(), 0),
            BucketEntry::new("2024-02-29 00:00:00".to_owned(), 5),
            BucketEntry::new("2024-03-01 00:00:00".to_owned(), 0),
        ]
    );

    // Week truncation to Monday (2026-01-07 is Wednesday -> Monday 2026-01-05)
    let w_start = chrono::NaiveDate::from_ymd_opt(2026, 1, 7)
        .unwrap()
        .and_hms_opt(10, 0, 0)
        .unwrap();
    let w_end = chrono::NaiveDate::from_ymd_opt(2026, 1, 14)
        .unwrap()
        .and_hms_opt(10, 0, 0)
        .unwrap();
    let w_req = TimeBucketRequest::new(id_field(), TimeBucketUnit::Week, "UTC")
        .unwrap()
        .with_fill_missing(w_start, w_end)
        .unwrap();
    assert_eq!(
        w_req.apply_fill_missing(Vec::new()),
        vec![
            BucketEntry::new("2026-01-05 00:00:00".to_owned(), 0),
            BucketEntry::new("2026-01-12 00:00:00".to_owned(), 0),
        ]
    );

    // Month across year rollover (Nov 2025 -> Feb 2026)
    let m_start = chrono::NaiveDate::from_ymd_opt(2025, 11, 20)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let m_end = chrono::NaiveDate::from_ymd_opt(2026, 2, 5)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let m_req = TimeBucketRequest::new(id_field(), TimeBucketUnit::Month, "UTC")
        .unwrap()
        .with_fill_missing(m_start, m_end)
        .unwrap();
    assert_eq!(
        m_req.apply_fill_missing(vec![BucketEntry::new("2026-01-01 00:00:00".to_owned(), 9)]),
        vec![
            BucketEntry::new("2025-11-01 00:00:00".to_owned(), 0),
            BucketEntry::new("2025-12-01 00:00:00".to_owned(), 0),
            BucketEntry::new("2026-01-01 00:00:00".to_owned(), 9),
            BucketEntry::new("2026-02-01 00:00:00".to_owned(), 0),
        ]
    );

    // Exact 1000 buckets allowed, 1001 rejected
    let start_1000 = chrono::NaiveDate::from_ymd_opt(2020, 1, 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let ok_1000 = start_1000 + chrono::Duration::days(999);
    let err_1001 = start_1000 + chrono::Duration::days(1000);
    assert!(
        TimeBucketRequest::new(id_field(), TimeBucketUnit::Day, "UTC")
            .unwrap()
            .with_fill_missing(start_1000, ok_1000)
            .is_ok()
    );
    assert!(matches!(
        TimeBucketRequest::new(id_field(), TimeBucketUnit::Day, "UTC")
            .unwrap()
            .with_fill_missing(start_1000, err_1001),
        Err(ParamError::TooComplex(_))
    ));
}

#[cfg(feature = "aip160")]
#[test]
fn aip160_covers_escapes_precedence_negations_sql_injection_and_budgets() {
    let policy = QueryPolicy::default();

    // Single-quoted escapes + SQL injection literal safely parsed as scalar
    let q = sift_query_core::aip160::parse::<RichEntity>(
        r#"name = 'o\'reilly \\' OR name = "'; DROP TABLE items; --""#,
        &policy,
    )
    .unwrap();
    assert!(q.predicate().root().is_some());

    // All negatable comparators with both NOT and -
    for expr in [
        "NOT id = 1",
        "NOT id != 1",
        "NOT id < 1",
        "NOT id <= 1",
        "NOT id > 1",
        "NOT id >= 1",
        "-id = 1",
        "-id != 1",
        "-id < 1",
        "-id <= 1",
        "-id > 1",
        "-id >= 1",
    ] {
        assert!(
            sift_query_core::aip160::parse::<RichEntity>(expr, &policy).is_ok(),
            "expected valid negated AIP-160 expression: {expr}"
        );
    }

    // Precedence: AND binds tighter than OR
    let prec =
        sift_query_core::aip160::parse::<RichEntity>("id = 1 OR id = 2 AND name:alice", &policy)
            .unwrap();
    assert!(prec.predicate().root().is_some());

    // Syntax error cases
    for bad in [
        "id = 1)",
        "(id = 1",
        "id =",
        "id == 1",
        "AND = 1",
        "OR = 1",
        "NOT = 1",
        "- (id = 1)",
        "-name:foo",
        r#"name = "bad\nescape""#,
        r#"name = "dangling\"#,
        "id = 1 trailing",
    ] {
        assert!(
            sift_query_core::aip160::parse::<RichEntity>(bad, &policy).is_err(),
            "expected invalid AIP-160 expression to fail: {bad}"
        );
    }

    // Budget enforcement: max_raw_query_bytes
    let mut small_limits = sift_query_core::QueryLimits::default();
    small_limits.max_raw_query_bytes = 12;
    let tight_bytes =
        QueryPolicy::new(sift_query_core::ParamNames::default(), small_limits).unwrap();
    assert!(matches!(
        sift_query_core::aip160::parse::<RichEntity>("id = 1 AND id = 2", &tight_bytes),
        Err(ParamError::TooComplex(_))
    ));

    // Budget enforcement: max_group_depth
    let mut depth_limits = sift_query_core::QueryLimits::default();
    depth_limits.max_group_depth = 2;
    let tight_depth =
        QueryPolicy::new(sift_query_core::ParamNames::default(), depth_limits).unwrap();
    assert!(matches!(
        sift_query_core::aip160::parse::<RichEntity>("(((id = 1)))", &tight_depth),
        Err(ParamError::TooComplex(_))
    ));

    // Budget enforcement: max_conditions
    let mut cond_limits = sift_query_core::QueryLimits::default();
    cond_limits.max_conditions = 2;
    let tight_cond = QueryPolicy::new(sift_query_core::ParamNames::default(), cond_limits).unwrap();
    assert!(matches!(
        sift_query_core::aip160::parse::<RichEntity>("id = 1 AND id = 2 AND id = 3", &tight_cond),
        Err(ParamError::TooComplex(_))
    ));
}
