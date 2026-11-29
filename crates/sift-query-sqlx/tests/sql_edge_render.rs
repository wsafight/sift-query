//! Renderer edge cases: predicate arity failures, deep boolean trees, custom
//! operator casts, alias quoting, and paging arithmetic limits.

#[allow(dead_code, unused_imports)]
#[path = "renderer_coverage/support.rs"]
mod support;

use sift_query_core::{Condition, PredicateArena, PredicatePhase};
use sift_query_sqlx::RenderError;
use support::*;

fn user_plan(query: &str) -> QueryPlan<User> {
    plan::<User>(query, QueryTarget::TypedPage)
}

fn condition(field: FieldId, operator: Operator, values: Vec<ScalarValue>) -> Condition {
    Condition {
        field,
        operator,
        values,
        ignore_case: false,
        phase: PredicatePhase::Row,
    }
}

// ---------------------------------------------------------------------------
// Condition arity and value-type validation
// ---------------------------------------------------------------------------

#[test]
fn a_between_condition_with_one_value_is_reported() {
    let mut built = user_plan("");
    built.row_predicate = PredicateArena::from_condition(condition(
        FieldId(0),
        Operator::Between,
        vec![ScalarValue::I64(1)],
    ));
    assert_eq!(
        PgRenderer.render_list(&built).unwrap_err(),
        RenderError::InvalidCondition("id needs two values".to_owned())
    );
}

#[test]
fn a_between_condition_with_three_values_is_reported() {
    let mut built = user_plan("");
    built.row_predicate = PredicateArena::from_condition(condition(
        FieldId(0),
        Operator::NotBetween,
        vec![
            ScalarValue::I64(1),
            ScalarValue::I64(2),
            ScalarValue::I64(3),
        ],
    ));
    assert_eq!(
        PgRenderer.render_list(&built).unwrap_err(),
        RenderError::InvalidCondition("id needs two values".to_owned())
    );
}

#[test]
fn an_empty_in_list_is_reported_before_reaching_the_database() {
    let mut built = user_plan("");
    built.row_predicate =
        PredicateArena::from_condition(condition(FieldId(0), Operator::InList, Vec::new()));
    assert!(matches!(
        PgRenderer.render_list(&built).unwrap_err(),
        RenderError::InvalidCondition(_)
    ));
}

#[test]
fn an_or_like_without_patterns_is_reported() {
    let mut built = user_plan("");
    built.row_predicate =
        PredicateArena::from_condition(condition(FieldId(1), Operator::OrLike, Vec::new()));
    assert_eq!(
        PgRenderer.render_list(&built).unwrap_err(),
        RenderError::InvalidCondition("name requires at least one pattern".to_owned())
    );
}

#[test]
fn like_operators_reject_non_text_values() {
    for operator in [Operator::StartWith, Operator::EndWith, Operator::Contain] {
        let mut built = user_plan("");
        built.row_predicate = PredicateArena::from_condition(condition(
            FieldId(1),
            operator,
            vec![ScalarValue::I64(1)],
        ));
        assert_eq!(
            PgRenderer.render_list(&built).unwrap_err(),
            RenderError::InvalidCondition("name needs a text value".to_owned()),
            "{operator:?}"
        );
    }
    let mut built = user_plan("");
    built.row_predicate = PredicateArena::from_condition(condition(
        FieldId(1),
        Operator::NotLike,
        vec![ScalarValue::I64(1)],
    ));
    assert_eq!(
        PgRenderer.render_list(&built).unwrap_err(),
        RenderError::InvalidCondition("name needs a text pattern".to_owned())
    );
}

#[test]
fn in_list_rejects_mixed_element_types_through_the_renderer() {
    let mut built = user_plan("");
    built.row_predicate = PredicateArena::from_condition(condition(
        FieldId(0),
        Operator::InList,
        vec![ScalarValue::I64(1), ScalarValue::I32(2)],
    ));
    assert!(matches!(
        PgRenderer.render_list(&built).unwrap_err(),
        RenderError::InvalidCondition(_)
    ));
}

// ---------------------------------------------------------------------------
// Deeply nested boolean trees
// ---------------------------------------------------------------------------

#[test]
fn deeply_nested_boolean_trees_render_balanced_parentheses() {
    let policy = QueryPolicy::default();
    let id = FieldRef::<User, i64, ScalarKind>::new(FieldId(0));
    let mut tree = FilterExpr::eq(id, 0_i64).unwrap();
    for level in 1..30_i64 {
        // Each wrap adds one real nesting level with a fresh leaf.
        tree = FilterExpr::all([tree, FilterExpr::eq(id, level).unwrap()]).unwrap();
    }
    let query = QueryBuilder::<User>::new(&policy)
        .filter(tree)
        .build()
        .unwrap();
    let built =
        QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap();
    let rendered = PgRenderer.render_list(&built).unwrap();
    let open = rendered.sql.chars().filter(|c| *c == '(').count();
    let close = rendered.sql.chars().filter(|c| *c == ')').count();
    assert_eq!(open, close, "unbalanced parentheses: {}", rendered.sql);
    assert!(open >= 29, "expected deep nesting in {}", rendered.sql);
    // Thirty leaf binds plus LIMIT and OFFSET.
    assert_eq!(rendered.binds.len(), 32, "{}", rendered.sql);
    for (index, bind) in rendered.binds[..30].iter().enumerate() {
        assert_eq!(
            *bind,
            PgBindValue::Scalar(ScalarValue::I64(i64::try_from(index).unwrap())),
            "bind order must follow the tree walk"
        );
    }
}

#[test]
fn alternating_and_or_nests_bind_in_tree_order() {
    let policy = QueryPolicy::default();
    let id = FieldRef::<User, i64, ScalarKind>::new(FieldId(0));
    let one = FilterExpr::eq(id, 1_i64).unwrap();
    let two = FilterExpr::eq(id, 2_i64).unwrap();
    let three = FilterExpr::eq(id, 3_i64).unwrap();
    let inner = FilterExpr::any([two, three]).unwrap();
    let root = FilterExpr::all([one, inner]).unwrap();
    let query = QueryBuilder::<User>::new(&policy)
        .filter(root)
        .build()
        .unwrap();
    let built =
        QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap();
    let rendered = PgRenderer.render_list(&built).unwrap();
    assert!(
        rendered
            .sql
            .contains("(u.id = $1 AND (u.id = $2 OR u.id = $3))"),
        "{}",
        rendered.sql
    );
}

// ---------------------------------------------------------------------------
// Custom operators
// ---------------------------------------------------------------------------

#[test]
fn typed_custom_operators_cast_their_bind_placeholders() {
    let operator = CustomOperator::typed(
        "within",
        "{field} <@ {0}",
        1,
        ValueType::I64,
        ValueType::I64,
    )
    .unwrap();
    let field = FieldRef::<User, i64, ScalarKind>::new(FieldId(0));
    let expression = FilterExpr::custom(field, operator, [5_i64]).unwrap();
    let policy = QueryPolicy::default();
    let query = QueryBuilder::<User>::new(&policy)
        .filter(expression)
        .build()
        .unwrap();
    let built =
        QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap();
    let rendered = PgRenderer.render_list(&built).unwrap();
    assert!(
        rendered.sql.contains("u.id <@ $1::bigint"),
        "{}",
        rendered.sql
    );
    assert_eq!(rendered.binds[0], PgBindValue::Scalar(ScalarValue::I64(5)));
}

#[test]
fn untyped_custom_operators_do_not_cast_their_placeholders() {
    let operator = CustomOperator::new("plain_cmp", "{field} <> {0}", 1).unwrap();
    let field = FieldRef::<User, i64, ScalarKind>::new(FieldId(0));
    let expression = FilterExpr::custom(field, operator, [5_i64]).unwrap();
    let policy = QueryPolicy::default();
    let query = QueryBuilder::<User>::new(&policy)
        .filter(expression)
        .build()
        .unwrap();
    let built =
        QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap();
    let rendered = PgRenderer.render_list(&built).unwrap();
    assert!(rendered.sql.contains("u.id <> $1"), "{}", rendered.sql);
    assert!(!rendered.sql.contains("$1::"), "{}", rendered.sql);
}

// ---------------------------------------------------------------------------
// Alias quoting
// ---------------------------------------------------------------------------

static QUOTE_ALIAS_FIELDS: &[FieldMeta] = &[FieldMeta {
    id: FieldId(0),
    public_name: "id",
    column: "u.id",
    result_alias: Some("weird\"alias"),
    value_type: ValueType::I64,
    kind: FieldKind::Scalar,
    filterable: true,
    selectable: true,
    sortable: true,
    operators: OperatorSet(ID_OPS),
}];

static QUOTE_ALIAS_META: EntityMeta = EntityMeta {
    entity_name: "Quoted",
    from: "app_user u",
    base_where: None,
    fixed_having: None,
    distinct: false,
    fields: QUOTE_ALIAS_FIELDS,
    default_order: ORDER,
    stable_order: ORDER,
    limits: EntityLimits {
        max_page_size: 100,
        max_offset: 20_000,
        timeout_ms: 5_000,
    },
    schema_fingerprint: 41,
};

struct Quoted;
impl SearchEntity for Quoted {
    const META: &'static EntityMeta = &QUOTE_ALIAS_META;
}

#[test]
fn double_quotes_in_result_aliases_are_doubled_not_injected() {
    let rendered = PgRenderer
        .render_list(&plan::<Quoted>("", QueryTarget::TypedPage))
        .unwrap();
    assert!(
        rendered.sql.contains("u.id AS \"weird\"\"alias\""),
        "{}",
        rendered.sql
    );
    // A naive concatenation would leave an unescaped bare quote sequence.
    assert!(!rendered.sql.contains("AS \"weird\"alias\""));
}

static UNICODE_ALIAS_FIELDS: &[FieldMeta] = &[FieldMeta {
    id: FieldId(0),
    public_name: "id",
    column: "u.id",
    result_alias: Some("名前"),
    value_type: ValueType::I64,
    kind: FieldKind::Scalar,
    filterable: true,
    selectable: true,
    sortable: true,
    operators: OperatorSet(ID_OPS),
}];

static UNICODE_ALIAS_META: EntityMeta = EntityMeta {
    fields: UNICODE_ALIAS_FIELDS,
    schema_fingerprint: 42,
    ..QUOTE_ALIAS_META
};

struct UnicodeAlias;
impl SearchEntity for UnicodeAlias {
    const META: &'static EntityMeta = &UNICODE_ALIAS_META;
}

#[test]
fn unicode_aliases_are_quoted_verbatim() {
    let rendered = PgRenderer
        .render_list(&plan::<UnicodeAlias>("", QueryTarget::TypedPage))
        .unwrap();
    assert!(
        rendered.sql.contains("u.id AS \"名前\""),
        "{}",
        rendered.sql
    );
}

// ---------------------------------------------------------------------------
// Paging arithmetic
// ---------------------------------------------------------------------------

#[test]
fn an_offset_beyond_i64_is_reported_instead_of_wrapping() {
    let mut built = user_plan("");
    built.paging.offset = u64::MAX;
    assert_eq!(
        PgRenderer.render_list(&built).unwrap_err(),
        RenderError::InvalidCondition("offset overflow".to_owned())
    );
    assert_eq!(
        PgRenderer.render_window_list(&built).unwrap_err(),
        RenderError::InvalidCondition("offset overflow".to_owned())
    );
}

#[test]
fn a_maximum_in_range_offset_still_renders() {
    let mut built = user_plan("");
    built.paging.offset = i64::MAX as u64;
    let rendered = PgRenderer.render_list(&built).unwrap();
    assert!(rendered.sql.ends_with("LIMIT $1 OFFSET $2"));
    assert_eq!(
        rendered.binds.last(),
        Some(&PgBindValue::Scalar(ScalarValue::I64(i64::MAX)))
    );
}

// ---------------------------------------------------------------------------
// Order rendering
// ---------------------------------------------------------------------------

#[test]
fn mixed_direction_multi_key_orders_render_null_ordering_explicitly() {
    let rendered = PgRenderer
        .render_list(&plan::<User>("sort=name&order=asc", QueryTarget::TypedPage))
        .unwrap();
    // Asc keys sort nulls last; the appended stable id key does too.
    assert!(
        rendered
            .sql
            .contains("ORDER BY u.name ASC NULLS LAST, u.id ASC NULLS LAST"),
        "{}",
        rendered.sql
    );

    let rendered = PgRenderer
        .render_list(&plan::<User>(
            "sort=name&order=desc",
            QueryTarget::TypedPage,
        ))
        .unwrap();
    assert!(
        rendered
            .sql
            .contains("ORDER BY u.name DESC NULLS FIRST, u.id ASC NULLS LAST"),
        "{}",
        rendered.sql
    );
}

#[test]
fn no_filter_queries_render_no_where_keyword() {
    let raw = RawParams::parse("").unwrap();
    let policy = QueryPolicy::default();
    let query = ParamParser::new(&policy)
        .unwrap()
        .parse::<Typed>(&raw)
        .unwrap();
    let built =
        QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap();
    let rendered = PgRenderer.render_list(&built).unwrap();
    // Typed has no base_where; an unfiltered query must not invent one.
    assert!(!rendered.sql.contains("WHERE"), "{}", rendered.sql);
}

#[test]
fn always_true_and_always_false_compose_without_dropping_binds() {
    let rendered = PgRenderer
        .render_list(&user_plan("id-op=at&name=a&name-op=ct"))
        .unwrap();
    assert!(
        rendered.sql.contains("1 = 1 AND u.name LIKE"),
        "{}",
        rendered.sql
    );
    let rendered = PgRenderer.render_list(&user_plan("id-op=af")).unwrap();
    assert!(rendered.sql.contains("1 = 0"), "{}", rendered.sql);
}
