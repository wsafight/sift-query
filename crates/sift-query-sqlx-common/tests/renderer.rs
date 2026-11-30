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
    #[search_field(
        column = "u.name",
        sortable,
        operators = [Eq, StartWith, EndWith, Contain, NotLike, OrLike, IsNull]
    )]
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

fn user_plan(
    build: impl FnOnce(QueryBuilder<'_, User>) -> QueryBuilder<'_, User>,
) -> QueryPlan<User> {
    let policy = QueryPolicy::default();
    let query = build(QueryBuilder::<User>::new(&policy)).build().unwrap();
    QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedList).unwrap()
}

fn score_plan(
    build: impl FnOnce(QueryBuilder<'_, Score>) -> QueryBuilder<'_, Score>,
) -> QueryPlan<Score> {
    let policy = QueryPolicy::default();
    let query = build(QueryBuilder::<Score>::new(&policy)).build().unwrap();
    QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::MapPage).unwrap()
}

#[test]
fn summary_output_type_maps_numeric_aggregates() {
    assert_eq!(
        summary_output_type(AggregateFn::Sum, ValueType::I32).unwrap(),
        ValueType::I64
    );
    assert_eq!(
        summary_output_type(AggregateFn::Sum, ValueType::I64).unwrap(),
        ValueType::I64
    );
    assert_eq!(
        summary_output_type(AggregateFn::Sum, ValueType::F32).unwrap(),
        ValueType::F64
    );
    assert_eq!(
        summary_output_type(AggregateFn::Sum, ValueType::F64).unwrap(),
        ValueType::F64
    );
    assert_eq!(
        summary_output_type(AggregateFn::Avg, ValueType::I32).unwrap(),
        ValueType::F64
    );
    assert_eq!(
        summary_output_type(AggregateFn::Min, ValueType::Text).unwrap(),
        ValueType::Text
    );
    assert_eq!(
        summary_output_type(AggregateFn::Max, ValueType::Bool).unwrap(),
        ValueType::Bool
    );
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
    assert!(
        rendered
            .sql
            .starts_with("SELECT u.id AS `id`, u.name AS `name`"),
        "{}",
        rendered.sql
    );
    assert!(rendered.sql.contains("FROM app_user u"));
    assert!(
        rendered
            .sql
            .contains("WHERE u.deleted = false AND u.id = ?"),
        "{}",
        rendered.sql
    );
    assert!(rendered.sql.contains("ORDER BY"), "{}", rendered.sql);
    assert!(
        rendered.sql.ends_with("LIMIT ? OFFSET ?"),
        "{}",
        rendered.sql
    );
    // Binds: predicate value, then limit, then offset.
    assert_eq!(rendered.binds.len(), 3);
    assert_eq!(rendered.binds[0], ScalarValue::I64(7));
    assert_eq!(
        rendered.binds[1],
        ScalarValue::I64(i64::from(plan.paging.size))
    );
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
    assert!(
        rendered.sql.contains("u.name LIKE ? ESCAPE '!'"),
        "{}",
        rendered.sql
    );
    match &rendered.binds[0] {
        ScalarValue::Text(pattern) => {
            assert_eq!(
                pattern, "a!%b!_c!!d%",
                "wildcards escaped, trailing wildcard added"
            );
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
    assert!(
        rendered.sql.contains("u.id IN (?, ?, ?)"),
        "{}",
        rendered.sql
    );
    assert_eq!(
        rendered.binds[..3],
        [
            ScalarValue::I64(1),
            ScalarValue::I64(2),
            ScalarValue::I64(3)
        ]
    );
}

#[test]
fn case_insensitive_eq_wraps_both_sides_in_lower() {
    let plan = user_plan(|builder| builder.eq_ignore_case(UserFields::NAME, "ALICE"));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(
        rendered.sql.contains("LOWER(u.name) = LOWER(?)"),
        "{}",
        rendered.sql
    );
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
    let error = Renderer::new(Dialect::MySql)
        .render_list(&plan)
        .unwrap_err();
    assert_eq!(error, RenderError::WrongTarget);
}

#[test]
fn render_count_is_flat_for_plain_entities() {
    let plan = user_plan(|builder| builder.eq(UserFields::ID, 1_i64));
    let rendered = Renderer::new(Dialect::MySql).render_count(&plan).unwrap();
    assert!(
        rendered
            .sql
            .starts_with("SELECT COUNT(*) AS sq_count FROM app_user u"),
        "{}",
        rendered.sql
    );
    assert!(!rendered.sql.contains("sq_source"));
    // Count queries never bind paging values.
    assert_eq!(rendered.binds.len(), 1);
}

#[test]
fn grouped_entities_count_through_a_subquery() {
    let plan = score_plan(|builder| builder);
    let rendered = Renderer::new(Dialect::MySql).render_count(&plan).unwrap();
    assert!(
        rendered
            .sql
            .starts_with("SELECT COUNT(*) AS sq_count FROM (SELECT"),
        "{}",
        rendered.sql
    );
    assert!(
        rendered.sql.contains("GROUP BY s.course_id"),
        "{}",
        rendered.sql
    );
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
    assert!(
        rendered.sql.contains("COUNT(*) AS `sq_count`"),
        "{}",
        rendered.sql
    );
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
    assert_eq!(
        second.binds[0],
        ScalarValue::I64(2),
        "binds rebuilt from the new plan"
    );

    // A structurally different query produces different SQL.
    let third_plan = user_plan(|builder| builder.gt(UserFields::ID, 5_i64));
    let third = renderer.render_list(&third_plan).unwrap();
    assert_ne!(first.sql, third.sql);
}

#[test]
fn between_requires_exactly_two_bound_values() {
    let plan = user_plan(|builder| builder.between(UserFields::ID, 1_i64, 9_i64));
    let rendered = Renderer::new(Dialect::MySql).render_list(&plan).unwrap();
    assert!(
        rendered.sql.contains("u.id BETWEEN ? AND ?"),
        "{}",
        rendered.sql
    );
    assert_eq!(rendered.binds[0], ScalarValue::I64(1));
    assert_eq!(rendered.binds[1], ScalarValue::I64(9));
}

#[test]
fn templates_preserve_like_escaping_and_raw_patterns_across_cache_hits() {
    for dialect in [Dialect::Sqlite, Dialect::MySql] {
        let renderer = Renderer::new(dialect);

        // StartWith / EndWith / Contain escape %, _, and ! on both cold render and cache hit.
        for (op_name, build_first, build_second, expected_first, expected_second) in [
            (
                "start_with",
                user_plan(|b| b.starts_with(UserFields::NAME, "a%b_c!d".to_owned())),
                user_plan(|b| b.starts_with(UserFields::NAME, "x_y%z".to_owned())),
                "a!%b!_c!!d%",
                "x!_y!%z%",
            ),
            (
                "end_with",
                user_plan(|b| b.ends_with(UserFields::NAME, "a%b".to_owned())),
                user_plan(|b| b.ends_with(UserFields::NAME, "c_d".to_owned())),
                "%a!%b",
                "%c!_d",
            ),
            (
                "contain",
                user_plan(|b| b.contains(UserFields::NAME, "100%_ok!".to_owned())),
                user_plan(|b| b.contains(UserFields::NAME, "a!b".to_owned())),
                "%100!%!_ok!!%",
                "%a!!b%",
            ),
        ] {
            let first = renderer.render_list(&build_first).unwrap();
            let second = renderer.render_list(&build_second).unwrap();
            assert_eq!(first.sql, second.sql, "{dialect:?} {op_name}");
            assert!(
                first.sql.contains("ESCAPE '!'"),
                "{dialect:?} {op_name}: {}",
                first.sql
            );
            assert_eq!(first.binds[0], ScalarValue::Text(expected_first.to_owned()));
            assert_eq!(
                second.binds[0],
                ScalarValue::Text(expected_second.to_owned())
            );
        }

        // NotLike keeps raw user wildcards without ESCAPE on both cold render and cache hit.
        let nk_first = renderer
            .render_list(&user_plan(|b| {
                b.not_like(UserFields::NAME, "%err_1%".to_owned())
            }))
            .unwrap();
        let nk_second = renderer
            .render_list(&user_plan(|b| {
                b.not_like(UserFields::NAME, "%warn!2%".to_owned())
            }))
            .unwrap();
        assert_eq!(nk_first.sql, nk_second.sql);
        assert!(!nk_first.sql.contains("ESCAPE '!'"), "{}", nk_first.sql);
        assert_eq!(nk_first.binds[0], ScalarValue::Text("%err_1%".to_owned()));
        assert_eq!(nk_second.binds[0], ScalarValue::Text("%warn!2%".to_owned()));

        // OrLike keeps every raw user pattern without ESCAPE on both cold render and cache hit.
        let ol_first = renderer
            .render_list(&user_plan(|b| {
                b.or_like(
                    UserFields::NAME,
                    ["%alpha%".to_owned(), "beta_1".to_owned()],
                )
            }))
            .unwrap();
        let ol_second = renderer
            .render_list(&user_plan(|b| {
                b.or_like(
                    UserFields::NAME,
                    ["%gamma%".to_owned(), "delta!2".to_owned()],
                )
            }))
            .unwrap();
        assert_eq!(ol_first.sql, ol_second.sql);
        assert!(!ol_first.sql.contains("ESCAPE '!'"), "{}", ol_first.sql);
        assert_eq!(ol_first.binds[0], ScalarValue::Text("%alpha%".to_owned()));
        assert_eq!(ol_first.binds[1], ScalarValue::Text("beta_1".to_owned()));
        assert_eq!(ol_second.binds[0], ScalarValue::Text("%gamma%".to_owned()));
        assert_eq!(ol_second.binds[1], ScalarValue::Text("delta!2".to_owned()));
    }
}

#[test]
fn render_sum_works_across_dialects_and_cache_hits() {
    let sum_plan = |threshold: i64| {
        let policy = QueryPolicy::default();
        let query = QueryBuilder::<User>::new(&policy)
            .gt(UserFields::ID, threshold)
            .build()
            .unwrap();
        QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::Sum).unwrap()
    };

    for dialect in [Dialect::Sqlite, Dialect::MySql] {
        let renderer = Renderer::new(dialect);
        let first_plan = sum_plan(10);
        let second_plan = sum_plan(20);
        let first = renderer
            .render_sum(&first_plan, UserFields::ID.id())
            .unwrap();
        let second = renderer
            .render_sum(&second_plan, UserFields::ID.id())
            .unwrap();
        assert_eq!(first.sql, second.sql);
        assert!(
            std::sync::Arc::ptr_eq(&first.sql, &second.sql),
            "cached template hits should reuse the Arc<str> SQL buffer"
        );
        assert!(first.sql.contains("SUM("), "{}", first.sql);
        assert_eq!(first.binds, vec![ScalarValue::I64(10)]);
        assert_eq!(second.binds, vec![ScalarValue::I64(20)]);

        // Non-Sum targets and non-numeric columns are rejected.
        let list_plan = user_plan(|b| b.gt(UserFields::ID, 10_i64));
        assert!(matches!(
            renderer.render_sum(&list_plan, UserFields::ID.id()),
            Err(RenderError::WrongTarget)
        ));
        assert!(
            renderer
                .render_sum(&first_plan, UserFields::NAME.id())
                .is_err()
        );
    }
}

#[test]
fn custom_operator_binds_positional_placeholders_in_template_order() {
    use sift_query::{Condition, CustomOperator, Operator, PredicateArena, PredicatePhase};

    for dialect in [Dialect::Sqlite, Dialect::MySql] {
        let renderer = Renderer::new(dialect);

        // Repeated placeholder emits one bind per occurrence.
        let repeated = CustomOperator::new("dup", "({field} = {0} OR {field} = {0})", 1).unwrap();
        let mut plan = user_plan(|b| b.eq(UserFields::ID, 1_i64));
        plan.row_predicate = PredicateArena::from_condition(Condition {
            field: UserFields::ID.id(),
            operator: Operator::Custom(repeated),
            values: vec![ScalarValue::I64(42)],
            ignore_case: false,
            phase: PredicatePhase::Row,
        });
        let query = renderer.render_list(&plan).unwrap();
        assert!(
            query.sql.contains("(u.id = ? OR u.id = ?)"),
            "{}",
            query.sql
        );
        assert_eq!(
            query.binds[..2],
            [ScalarValue::I64(42), ScalarValue::I64(42)]
        );

        // Reversed placeholder order binds values in SQL template order, not argument order.
        let reversed =
            CustomOperator::new("rev_between", "({field} >= {1} AND {field} <= {0})", 2).unwrap();
        plan.row_predicate = PredicateArena::from_condition(Condition {
            field: UserFields::ID.id(),
            operator: Operator::Custom(reversed),
            values: vec![ScalarValue::I64(100), ScalarValue::I64(10)],
            ignore_case: false,
            phase: PredicatePhase::Row,
        });
        let query = renderer.render_list(&plan).unwrap();
        assert!(
            query.sql.contains("(u.id >= ? AND u.id <= ?)"),
            "{}",
            query.sql
        );
        assert_eq!(
            query.binds[..2],
            [ScalarValue::I64(10), ScalarValue::I64(100)]
        );

        // Out-of-range placeholder index fails cleanly instead of leaving literal `{1}` in SQL.
        let oob = CustomOperator::new("oob", "({field} = {0} AND {field} <> {1})", 2).unwrap();
        plan.row_predicate = PredicateArena::from_condition(Condition {
            field: UserFields::ID.id(),
            operator: Operator::Custom(oob),
            values: vec![ScalarValue::I64(7)],
            ignore_case: false,
            phase: PredicatePhase::Row,
        });
        assert!(matches!(
            renderer.render_list(&plan),
            Err(RenderError::InvalidCondition(_))
        ));

        // Malformed nested braces are rejected at operator construction time.
        assert!(
            CustomOperator::new("nested_braces", "({field} = '{{0}}' OR {field} = {0})", 1)
                .is_err()
        );

        // Repeated and reversed placeholders stay consistent across cold renders and cache hits.
        let combined = CustomOperator::new(
            "rev_repeat",
            "({field} >= {1} AND {field} <= {0} AND {field} <> {1})",
            2,
        )
        .unwrap();
        plan.row_predicate = PredicateArena::from_condition(Condition {
            field: UserFields::ID.id(),
            operator: Operator::Custom(combined),
            values: vec![ScalarValue::I64(100), ScalarValue::I64(10)],
            ignore_case: false,
            phase: PredicatePhase::Row,
        });
        let cold = renderer.render_list(&plan).unwrap();
        assert!(
            cold.sql.contains("(u.id >= ? AND u.id <= ? AND u.id <> ?)"),
            "{}",
            cold.sql
        );
        assert_eq!(
            cold.binds[..3],
            [
                ScalarValue::I64(10),
                ScalarValue::I64(100),
                ScalarValue::I64(10),
            ]
        );

        plan.row_predicate = PredicateArena::from_condition(Condition {
            field: UserFields::ID.id(),
            operator: Operator::Custom(combined),
            values: vec![ScalarValue::I64(200), ScalarValue::I64(20)],
            ignore_case: false,
            phase: PredicatePhase::Row,
        });
        let hot = renderer.render_list(&plan).unwrap();
        assert_eq!(hot.sql, cold.sql);
        assert_eq!(
            hot.binds[..3],
            [
                ScalarValue::I64(20),
                ScalarValue::I64(200),
                ScalarValue::I64(20),
            ]
        );
    }
}
