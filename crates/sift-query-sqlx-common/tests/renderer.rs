extern crate sift_query_core as sift_query;

use sift_query::{
    AggregateFn, QueryBuilder, QueryPlan, QueryPolicy, QueryTarget, ScalarValue, SearchOptions,
    ServerScope, SortOrder, ValueType,
};
use sift_query_derive::SearchEntity;
use sift_query_sqlx_common::{Dialect, RenderError, Renderer, summary_output_type};

#[derive(Debug, SearchEntity)]
#[search_entity(
    from = "app_user u",
    base_where = "u.deleted = false",
    default_order = "name:desc",
    stable_order = "id:asc"
)]
struct User {
    #[search_field(column = "u.id", sortable, operators = [Eq, InList, Gt, Between])]
    id: i64,
    #[search_field(column = "u.name", sortable, operators = [Eq, StartWith, Contain, IsNull])]
    name: String,
}

#[derive(Debug, SearchEntity)]
#[allow(dead_code)]
#[search_entity(
    from = "student_score s",
    default_order = "courseId:asc",
    stable_order = "courseId:asc"
)]
struct Score {
    #[search_field(
        name = "courseId",
        column = "s.course_id",
        kind = GroupKey,
        sortable,
        operators = [Eq]
    )]
    course_id: i64,
    #[search_field(column = "sum(s.score)", kind = Aggregate, operators = [Ge])]
    total: i64,
}

fn user_plan(build: impl FnOnce(QueryBuilder<'_, User>) -> QueryBuilder<'_, User>) -> QueryPlan<User> {
    let policy = QueryPolicy::default();
    let query = build(QueryBuilder::<User>::new(&policy)).build().unwrap();
    QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedList).unwrap()
}

fn score_plan(build: impl FnOnce(QueryBuilder<'_, Score>) -> QueryBuilder<'_, Score>) -> QueryPlan<Score> {
    let policy = QueryPolicy::default();
    let query = build(QueryBuilder::<Score>::new(&policy)).build().unwrap();
    QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::MapPage).unwrap()
}

#[test]
fn summary_output_type_maps_numeric_aggregates() {
    assert_eq!(summary_output_type(AggregateFn::Sum, ValueType::I32).unwrap(), ValueType::I64);
    assert_eq!(summary_output_type(AggregateFn::Sum, ValueType::I64).unwrap(), ValueType::I64);
    assert_eq!(summary_output_type(AggregateFn::Sum, ValueType::F32).unwrap(), ValueType::F64);
    assert_eq!(summary_output_type(AggregateFn::Sum, ValueType::F64).unwrap(), ValueType::F64);
    assert_eq!(summary_output_type(AggregateFn::Avg, ValueType::I32).unwrap(), ValueType::F64);
    assert_eq!(summary_output_type(AggregateFn::Min, ValueType::Text).unwrap(), ValueType::Text);
    assert_eq!(summary_output_type(AggregateFn::Max, ValueType::Bool).unwrap(), ValueType::Bool);
    for unsupported in [ValueType::Text, ValueType::Bool, ValueType::Bytes] {
        assert!(summary_output_type(AggregateFn::Sum, unsupported).is_err());
        assert!(summary_output_type(AggregateFn::Avg, unsupported).is_err());
    }
    assert!(summary_output_type(AggregateFn::Min, ValueType::Bytes).is_ok());
}

#[test]
fn render_list_composes_select_where_order_and_paging() {
    let plan = user_plan(|builder| builder.eq(UserFields::ID, 7_i64));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(rendered.sql.starts_with("SELECT u.id AS `id`, u.name AS `name`"), "{}", rendered.sql);
    assert!(rendered.sql.contains("FROM app_user u"));
    assert!(rendered.sql.contains("WHERE u.deleted = false AND u.id = ?"), "{}", rendered.sql);
    assert!(rendered.sql.contains("ORDER BY"), "{}", rendered.sql);
    assert!(rendered.sql.ends_with("LIMIT ? OFFSET ?"), "{}", rendered.sql);
    // Binds: predicate value, then limit, then offset.
    assert_eq!(rendered.binds.len(), 3);
    assert_eq!(rendered.binds[0], ScalarValue::I64(7));
    assert_eq!(rendered.binds[1], ScalarValue::I64(i64::from(plan.paging.size)));
    assert_eq!(rendered.binds[2], ScalarValue::I64(0));
}

#[test]
fn dialects_quote_aliases_differently() {
    let plan = user_plan(|builder| builder);
    let mysql = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    let sqlite = Renderer::new(Dialect::Sqlite).render_list(&plan).unwrap();
    assert!(mysql.sql.contains("`id`"), "{}", mysql.sql);
    assert!(sqlite.sql.contains("\"id\""), "{}", sqlite.sql);
    assert_ne!(mysql.sql, sqlite.sql);
    // Same shape id logic still depends on the SQL text.
    assert_ne!(mysql.shape_id, sqlite.shape_id);
}

#[test]
fn null_ordering_uses_portable_is_null_tiebreakers() {
    let plan = user_plan(|builder| builder.order_by(UserFields::NAME, SortOrder::Asc));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    // Ascending defaults to nulls last, which portable SQL expresses as
    // IS NULL ASC before the value ordering.
    assert!(
        rendered.sql.contains("u.name IS NULL ASC, u.name ASC"),
        "{}",
        rendered.sql
    );
    let plan = user_plan(|builder| builder.order_by(UserFields::NAME, SortOrder::Desc));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(
        rendered.sql.contains("u.name IS NULL DESC, u.name DESC"),
        "{}",
        rendered.sql
    );
}

#[test]
fn like_operators_escape_wildcards_and_add_escape_clause() {
    let plan = user_plan(|builder| builder.starts_with(UserFields::NAME, "a%b_c!d"));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(rendered.sql.contains("u.name LIKE ? ESCAPE '!'"), "{}", rendered.sql);
    match &rendered.binds[0] {
        ScalarValue::Text(pattern) => {
            assert_eq!(pattern, "a!%b!_c!!d%", "wildcards escaped, trailing wildcard added");
        }
        other => panic!("expected text bind, got {other:?}"),
    }
    let plan = user_plan(|builder| builder.contains(UserFields::NAME, "x"));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert_eq!(rendered.binds[0], ScalarValue::Text("%x%".to_owned()));
}

#[test]
fn in_list_expands_placeholders_per_element() {
    let plan = user_plan(|builder| builder.in_list(UserFields::ID, [1_i64, 2, 3]));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(rendered.sql.contains("u.id IN (?, ?, ?)"), "{}", rendered.sql);
    assert_eq!(
        rendered.binds[..3],
        [ScalarValue::I64(1), ScalarValue::I64(2), ScalarValue::I64(3)]
    );
}

#[test]
fn case_insensitive_eq_wraps_both_sides_in_lower() {
    let plan = user_plan(|builder| builder.eq_ignore_case(UserFields::NAME, "ALICE"));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(rendered.sql.contains("LOWER(u.name) = LOWER(?)"), "{}", rendered.sql);
}

#[test]
fn null_operators_render_without_binds() {
    let plan = user_plan(|builder| builder.is_null(UserFields::NAME));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(rendered.sql.contains("u.name IS NULL"), "{}", rendered.sql);
    // Only limit and offset bind values remain.
    assert_eq!(rendered.binds.len(), 2);
}

#[test]
fn render_list_rejects_count_plans() {
    let policy = QueryPolicy::default();
    let query = QueryBuilder::<User>::new(&policy).build().unwrap();
    let plan = QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::Count).unwrap();
    let error = Renderer::new(Dialect::MySql).render_list(&plan).unwrap_err();
    assert_eq!(error, RenderError::WrongTarget);
}

#[test]
fn render_count_is_flat_for_plain_entities() {
    let plan = user_plan(|builder| builder.eq(UserFields::ID, 1_i64));
    let rendered = Renderer::new(Dialect::MySql).render_count(&plan).unwrap();
    assert!(rendered.sql.starts_with("SELECT COUNT(*) AS sq_count FROM app_user u"), "{}", rendered.sql);
    assert!(!rendered.sql.contains("sq_source"));
    // Count queries never bind paging values.
    assert_eq!(rendered.binds.len(), 1);
}

#[test]
fn grouped_entities_count_through_a_subquery() {
    let plan = score_plan(|builder| builder);
    let rendered = Renderer::new(Dialect::MySql).render_count(&plan).unwrap();
    assert!(rendered.sql.starts_with("SELECT COUNT(*) AS sq_count FROM (SELECT"), "{}", rendered.sql);
    assert!(rendered.sql.contains("GROUP BY s.course_id"), "{}", rendered.sql);
    assert!(rendered.sql.ends_with(") sq_source"), "{}", rendered.sql);
}

#[test]
fn render_cluster_adds_summary_aggregates() {
    let plan = score_plan(|builder| builder);
    let options = SearchOptions::<Score>::builder()
        .sum(ScoreFields::TOTAL)
        .build()
        .unwrap();
    let rendered = Renderer::new(Dialect::MySql)
        .render_cluster(&plan, Some(&options))
        .unwrap();
    assert!(rendered.sql.contains("SUM("), "{}", rendered.sql);
    assert!(rendered.sql.contains("COUNT(*) AS `sq_count`"), "{}", rendered.sql);
    // Aggregate input type validation: TEXT fields cannot be summed.
    let user_plan = user_plan(|builder| builder);
    let options = SearchOptions::<User>::builder()
        .sum(UserFields::NAME)
        .build()
        .unwrap();
    let result = Renderer::new(Dialect::MySql).render_cluster(&user_plan, Some(&options));
    assert!(result.is_err(), "SUM over text must be rejected");
}

#[test]
fn templates_rebuild_binds_for_the_same_shape_with_new_values() {
    let renderer = Renderer::new(Dialect::MySql);
    let first_plan = user_plan(|builder| builder.eq(UserFields::ID, 1_i64));
    let second_plan = user_plan(|builder| builder.eq(UserFields::ID, 2_i64));
    let first = renderer.render_list(&first_plan).unwrap();
    let second = renderer.render_list(&second_plan).unwrap();
    assert_eq!(first.sql, second.sql, "same shape renders identical SQL");
    assert_eq!(first.shape_id, second.shape_id);
    assert_eq!(second.binds[0], ScalarValue::I64(2), "binds rebuilt from the new plan");

    // A structurally different query produces different SQL.
    let third_plan = user_plan(|builder| builder.gt(UserFields::ID, 5_i64));
    let third = renderer.render_list(&third_plan).unwrap();
    assert_ne!(first.sql, third.sql);
}

#[test]
fn between_requires_exactly_two_bound_values() {
    let plan = user_plan(|builder| builder.between(UserFields::ID, 1_i64, 9_i64));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(rendered.sql.contains("u.id BETWEEN ? AND ?"), "{}", rendered.sql);
    assert_eq!(rendered.binds[0], ScalarValue::I64(1));
    assert_eq!(rendered.binds[1], ScalarValue::I64(9));
}
