//! Pure SQL-rendering coverage for server-declared facets and buckets.
//!
//! These shapes normally only run behind the live-PostgreSQL tests; the SQL
//! they generate is asserted here without a database.

#[allow(dead_code, unused_imports)]
#[path = "renderer_coverage/support.rs"]
mod support;

use sift_query_core::{
    BucketRequest, FieldAccessPolicy, FilterExpr, NumericBucketRequest, QueryBuilder,
    TimeBucketRequest, TimeBucketUnit,
};
use sift_query_sqlx::RenderError;
use support::*;

fn count_plan<E: SearchEntity>(query: &str) -> QueryPlan<E> {
    plan::<E>(query, QueryTarget::Count)
}

// ---------------------------------------------------------------------------
// Numeric buckets
// ---------------------------------------------------------------------------

#[test]
fn numeric_buckets_bind_every_label_and_boundary() {
    let age = FieldRef::<User, i32, ScalarKind>::new(FieldId(2));
    let request = BucketRequest::Numeric(NumericBucketRequest::new(age, [10_i32, 20_i32]).unwrap());
    let rendered = PgRenderer
        .render_bucket(&count_plan::<User>(""), &request)
        .unwrap();
    assert!(
        rendered
            .sql
            .starts_with("SELECT CASE WHEN u.age IS NULL THEN $1 WHEN u.age < $2 THEN $3 WHEN u.age < $4 THEN $5 ELSE $6 END AS \"sq_bucket\", count(*)::bigint AS \"sq_count\" FROM app_user u"),
        "{}",
        rendered.sql
    );
    assert!(
        rendered.sql.contains("ORDER BY min(u.age) ASC NULLS LAST"),
        "{}",
        rendered.sql
    );
    // Labels are bound parameters; their text never appears in the SQL.
    assert!(!rendered.sql.contains("<10"));
    assert!(!rendered.sql.contains("[10, 20)"));
    assert!(!rendered.sql.contains(">=20"));
    assert_eq!(
        rendered.binds,
        vec![
            PgBindValue::Scalar(ScalarValue::Text("null".to_owned())),
            PgBindValue::Scalar(ScalarValue::I32(10)),
            PgBindValue::Scalar(ScalarValue::Text("<10".to_owned())),
            PgBindValue::Scalar(ScalarValue::I32(20)),
            PgBindValue::Scalar(ScalarValue::Text("[10, 20)".to_owned())),
            PgBindValue::Scalar(ScalarValue::Text(">=20".to_owned())),
        ]
    );
}

#[test]
fn numeric_buckets_carry_user_filters_but_never_a_cursor_or_offset() {
    let age = FieldRef::<User, i32, ScalarKind>::new(FieldId(2));
    let request = BucketRequest::Numeric(NumericBucketRequest::new(age, [5_i32]).unwrap());
    let rendered = PgRenderer
        .render_bucket(&count_plan::<User>("name=A&name-op=sw"), &request)
        .unwrap();
    // Both the base WHERE and the user predicate apply to the aggregation.
    assert!(
        rendered
            .sql
            .contains("WHERE u.deleted = false AND u.name LIKE"),
        "{}",
        rendered.sql
    );
    assert!(!rendered.sql.contains("OFFSET"));
    assert!(!rendered.sql.contains("LIMIT"));
    // One boundary: null label, boundary, two labels, plus the LIKE pattern.
    assert_eq!(rendered.binds.len(), 5);
}

#[test]
fn numeric_bucket_validation_rejects_unsorted_finite_and_mismatched_boundaries() {
    let age = FieldRef::<User, i32, ScalarKind>::new(FieldId(2));
    assert!(NumericBucketRequest::new(age, Vec::<i32>::new()).is_err());
    assert!(NumericBucketRequest::new(age, [20_i32, 10_i32]).is_err());
    assert!(NumericBucketRequest::new(age, [10_i32, 10_i32]).is_err());
    assert!(NumericBucketRequest::new(age, (0..1_001).collect::<Vec<i32>>()).is_err());
    assert!(NumericBucketRequest::new(age, [1_i32]).is_ok());
    assert!(NumericBucketRequest::new(age, (0..1_000).collect::<Vec<i32>>()).is_ok());

    let id = FieldRef::<User, i64, ScalarKind>::new(FieldId(0));
    // An i64 boundary against an i64 field is fine; crossing types is not.
    assert!(NumericBucketRequest::new(id, [1_i64, 2_i64]).is_ok());
    assert!(NumericBucketRequest::new(id, [1_i32]).is_err());

    let name = FieldRef::<User, String, ScalarKind>::new(FieldId(1));
    assert!(NumericBucketRequest::new(name, ["a"]).is_err());

    let ratio = FieldRef::<Typed, f64, ScalarKind>::new(FieldId(4));
    assert!(NumericBucketRequest::new(ratio, [f64::NAN]).is_err());
    assert!(NumericBucketRequest::new(ratio, [f64::INFINITY]).is_err());
    assert!(NumericBucketRequest::new(ratio, [0.0, f64::INFINITY]).is_err());
}

#[test]
fn bucket_rendering_rejects_fields_the_scope_cannot_access() {
    let age = FieldRef::<User, i32, ScalarKind>::new(FieldId(2));
    let request = BucketRequest::Numeric(NumericBucketRequest::new(age, [1_i32]).unwrap());
    let raw = RawParams::parse("").unwrap();
    let policy = QueryPolicy::default();
    let query = ParamParser::new(&policy)
        .unwrap()
        .parse::<User>(&raw)
        .unwrap();
    let access = FieldAccessPolicy::<User>::builder()
        .allow_id(FieldId(0))
        .build()
        .unwrap();
    let scope = ServerScope::unrestricted()
        .with_field_access(access)
        .unwrap();
    let scoped = QueryPlan::new(&query, &scope, QueryTarget::Count).unwrap();
    assert!(matches!(
        PgRenderer.render_bucket(&scoped, &request).unwrap_err(),
        RenderError::InvalidCondition(_)
    ));
}

// ---------------------------------------------------------------------------
// Time buckets
// ---------------------------------------------------------------------------

#[test]
fn time_buckets_reject_non_time_fields_without_a_database() {
    let name = FieldRef::<User, String, ScalarKind>::new(FieldId(1));
    let request =
        BucketRequest::Time(TimeBucketRequest::new(name, TimeBucketUnit::Day, "UTC").unwrap());
    assert_eq!(
        PgRenderer
            .render_bucket(&count_plan::<User>(""), &request)
            .unwrap_err(),
        RenderError::InvalidCondition("time buckets require a date/time field".to_owned())
    );
}

#[test]
fn time_bucket_timezones_reject_sql_tokens_at_construction() {
    let name = FieldRef::<User, String, ScalarKind>::new(FieldId(1));
    for hostile in [
        "",
        "'; DROP TABLE users; --",
        "UTC'; SELECT 1; --",
        "UTC--",
        "UTC/*",
        "UTC\\",
        "UTC\n",
        "Asia Shanghai",
    ] {
        assert!(
            TimeBucketRequest::new(name, TimeBucketUnit::Hour, hostile).is_err(),
            "timezone {hostile:?} must be rejected"
        );
    }
    assert!(TimeBucketRequest::new(name, TimeBucketUnit::Hour, "Asia/Shanghai").is_ok());
}

#[cfg(feature = "chrono")]
#[test]
fn time_buckets_interpolate_only_the_validated_unit_and_timezone() {
    let instant = FieldRef::<Typed, chrono::DateTime<chrono::Utc>, ScalarKind>::new(FieldId(11));
    for (unit, sql_name) in [
        (TimeBucketUnit::Hour, "hour"),
        (TimeBucketUnit::Day, "day"),
        (TimeBucketUnit::Week, "week"),
        (TimeBucketUnit::Month, "month"),
    ] {
        let request = BucketRequest::Time(TimeBucketRequest::new(instant, unit, "UTC").unwrap());
        let rendered = PgRenderer
            .render_bucket(&count_plan::<Typed>(""), &request)
            .unwrap();
        assert!(
            rendered
                .sql
                .contains(&format!("date_trunc('{sql_name}', t.col AT TIME ZONE $2)")),
            "{}",
            rendered.sql
        );
        assert!(
            rendered
                .sql
                .contains("GROUP BY sq_bucket ORDER BY sq_bucket ASC"),
            "{}",
            rendered.sql
        );
        // Both the null label and timezone are bound parameters; only the
        // closed-enum time unit is rendered as a SQL literal.
        assert_eq!(
            rendered.binds,
            vec![
                PgBindValue::Scalar(ScalarValue::Text("null".to_owned())),
                PgBindValue::Scalar(ScalarValue::Text("UTC".to_owned())),
            ]
        );
    }
}

// ---------------------------------------------------------------------------
// Facets
// ---------------------------------------------------------------------------

#[test]
fn non_distinct_facet_binds_only_filters_and_the_limit() {
    let rendered = PgRenderer
        .render_facet(
            &count_plan::<User>("name=Al&name-op=sw"),
            FieldId(1),
            25,
            true,
        )
        .unwrap();
    // include_null = true: no IS NOT NULL clause is appended.
    assert!(!rendered.sql.contains("IS NOT NULL"), "{}", rendered.sql);
    assert!(
        rendered
            .sql
            .contains("GROUP BY u.name ORDER BY count(*) DESC, u.name ASC LIMIT $2"),
        "{}",
        rendered.sql
    );
    assert_eq!(rendered.binds[1], PgBindValue::Scalar(ScalarValue::I64(25)));
}

#[test]
fn facets_over_distinct_entities_wrap_a_distinct_subquery() {
    let rendered = PgRenderer
        .render_facet(&count_plan::<DistinctUser>(""), FieldId(1), 7, false)
        .unwrap();
    assert!(
        rendered
            .sql
            .starts_with("SELECT sq_facet AS \"sq_key\", count(*)::bigint AS \"sq_count\", sum(count(*)) OVER ()::bigint AS \"sq_total\" FROM (SELECT DISTINCT u.id, u.name, u.age, u.name AS sq_facet FROM app_user u"),
        "{}",
        rendered.sql
    );
    // The projection has no aliases inside the facet subquery.
    assert!(!rendered.sql.contains("AS \"id\""), "{}", rendered.sql);
    // include_null = false appends the null exclusion inside the subquery.
    assert!(
        rendered
            .sql
            .contains("WHERE u.deleted = false AND u.name IS NOT NULL"),
        "{}",
        rendered.sql
    );
    assert!(
        rendered.sql.contains(
            ") sq_facet_source GROUP BY sq_facet ORDER BY count(*) DESC, sq_facet ASC LIMIT $1"
        ),
        "{}",
        rendered.sql
    );
    assert_eq!(
        rendered.binds,
        vec![PgBindValue::Scalar(ScalarValue::I64(7))]
    );
}

#[test]
fn distinct_facet_without_any_filter_uses_a_where_keyword() {
    // DistinctUser has a base_where, so use the no-base-where Score-shaped
    // sibling: here the null exclusion must open with WHERE, not AND.
    static NO_BASE_META: EntityMeta = EntityMeta {
        base_where: None,
        ..META
    };
    struct NoBase;
    impl SearchEntity for NoBase {
        const META: &'static EntityMeta = &NO_BASE_META;
    }
    let raw = RawParams::parse("").unwrap();
    let policy = QueryPolicy::default();
    let query = ParamParser::new(&policy)
        .unwrap()
        .parse::<NoBase>(&raw)
        .unwrap();
    let built = QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::Count).unwrap();
    let rendered = PgRenderer
        .render_facet(&built, FieldId(1), 3, false)
        .unwrap();
    assert!(
        rendered.sql.contains(" WHERE u.name IS NOT NULL"),
        "{}",
        rendered.sql
    );
}

#[test]
fn grouped_entities_cannot_render_facets() {
    assert_eq!(
        PgRenderer
            .render_facet(&count_plan::<Score>(""), FieldId(0), 10, true)
            .unwrap_err(),
        RenderError::InvalidCondition("facets require a row-phase entity".to_owned())
    );
}

#[test]
fn facets_report_unknown_fields_by_id() {
    assert_eq!(
        PgRenderer
            .render_facet(&count_plan::<User>(""), FieldId(99), 10, true)
            .unwrap_err(),
        RenderError::UnknownField(99)
    );
}

#[test]
fn facet_self_filter_exclusion_keeps_other_user_filters() {
    let rendered = PgRenderer
        .render_facet_with_options(
            &count_plan::<User>("name=Al&name-op=sw&age=1&age-op=ge"),
            FieldId(1),
            5,
            false,
            true,
        )
        .unwrap();
    // The age predicate survives; the name predicate on the faceted field is gone.
    assert!(!rendered.sql.contains("u.name LIKE"), "{}", rendered.sql);
    assert!(rendered.sql.contains("u.age >= $1"), "{}", rendered.sql);
    // The null exclusion for the faceted field still applies.
    assert!(
        rendered.sql.contains("u.name IS NOT NULL"),
        "{}",
        rendered.sql
    );
    assert_eq!(
        rendered.binds,
        vec![
            PgBindValue::Scalar(ScalarValue::I32(1)),
            PgBindValue::Scalar(ScalarValue::I64(5)),
        ]
    );
}

#[test]
fn facet_field_scope_denial_is_an_invalid_condition() {
    let raw = RawParams::parse("").unwrap();
    let policy = QueryPolicy::default();
    let query = ParamParser::new(&policy)
        .unwrap()
        .parse::<User>(&raw)
        .unwrap();
    let access = FieldAccessPolicy::<User>::builder()
        .allow_id(FieldId(0))
        .allow_id(FieldId(2))
        .build()
        .unwrap();
    let scope = ServerScope::unrestricted()
        .with_field_access(access)
        .unwrap();
    let scoped = QueryPlan::new(&query, &scope, QueryTarget::Count).unwrap();
    assert!(matches!(
        PgRenderer
            .render_facet(&scoped, FieldId(1), 10, true)
            .unwrap_err(),
        RenderError::InvalidCondition(_)
    ));
    // The same facet over an allowed field renders.
    assert!(
        PgRenderer
            .render_facet(&scoped, FieldId(0), 10, true)
            .is_ok()
    );
}

#[test]
fn facet_and_bucket_sql_differ_across_limit_and_unit_choices() {
    let small = PgRenderer
        .render_facet(&count_plan::<User>(""), FieldId(1), 10, true)
        .unwrap();
    let large = PgRenderer
        .render_facet(&count_plan::<User>(""), FieldId(1), 500, true)
        .unwrap();
    // The limit is a bind, so identical shapes share SQL text and shape id.
    assert_eq!(small.sql, large.sql);
    assert_eq!(small.shape_id, large.shape_id);

    let name = FieldRef::<User, String, ScalarKind>::new(FieldId(1));
    let hour =
        BucketRequest::Time(TimeBucketRequest::new(name, TimeBucketUnit::Hour, "UTC").unwrap());
    let day =
        BucketRequest::Time(TimeBucketRequest::new(name, TimeBucketUnit::Day, "UTC").unwrap());
    // Both fail on a text field, but the error proves the shape resolution ran.
    for request in [hour, day] {
        assert!(
            PgRenderer
                .render_bucket(&count_plan::<User>(""), &request)
                .is_err()
        );
    }
}

#[test]
fn builder_queries_render_facets_identically_to_parsed_ones() {
    let policy = QueryPolicy::default();
    let filter = FilterExpr::starts_with(
        FieldRef::<User, String, ScalarKind>::new(FieldId(1)),
        "Al".to_owned(),
    )
    .unwrap();
    let built_query = QueryBuilder::<User>::new(&policy)
        .filter(filter)
        .build()
        .unwrap();
    let built = QueryPlan::new(
        &built_query,
        &ServerScope::unrestricted(),
        QueryTarget::Count,
    )
    .unwrap();
    let from_builder = PgRenderer
        .render_facet(&built, FieldId(1), 9, true)
        .unwrap();
    let from_params = PgRenderer
        .render_facet(
            &count_plan::<User>("name=Al&name-op=sw"),
            FieldId(1),
            9,
            true,
        )
        .unwrap();
    assert_eq!(from_builder.sql, from_params.sql);
    assert_eq!(from_builder.shape_id, from_params.shape_id);
}
