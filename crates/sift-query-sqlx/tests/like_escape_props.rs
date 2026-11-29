//! Property tests for LIKE-pattern escaping and cache re-binding.
//!
//! The renderer escapes `%`, `_` and `\` with a backslash escape character;
//! these tests confirm arbitrary user input round-trips through the escaping
//! rules and always lands in binds rather than SQL text.

#[allow(dead_code, unused_imports)]
#[path = "renderer_coverage/support.rs"]
mod support;

use proptest::prelude::*;
use sift_query_sqlx::{PgRenderer, QueryShapeCache};
use support::*;

/// Reverses the renderer's backslash escaping inside a pattern body.
fn unescape(pattern: &str) -> String {
    let mut output = String::new();
    let mut chars = pattern.chars();
    while let Some(character) = chars.next() {
        if character == '\\' {
            if let Some(escaped) = chars.next() {
                output.push(escaped);
            }
        } else {
            output.push(character);
        }
    }
    output
}

fn body(pattern: &str, leading: bool, trailing: bool) -> &str {
    let start = usize::from(leading);
    let end = pattern.len() - usize::from(trailing);
    &pattern[start..end]
}

fn build_contains_query(input: &str) -> QueryPlan<User> {
    let policy = QueryPolicy::default();
    let filter = FilterExpr::contains(
        FieldRef::<User, String, ScalarKind>::new(FieldId(1)),
        input.to_owned(),
    )
    .unwrap();
    let query = QueryBuilder::<User>::new(&policy)
        .filter(filter)
        .build()
        .unwrap();
    QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn contain_patterns_unescape_back_to_the_input(input in ".*") {
        let plan = build_contains_query(&input);
        let rendered = PgRenderer.render_list(&plan).unwrap();
        prop_assert!(rendered.sql.contains("u.name LIKE $1 ESCAPE '\\'"), "{}", rendered.sql);
        let PgBindValue::Scalar(ScalarValue::Text(pattern)) = &rendered.binds[0] else {
            panic!("expected a text pattern bind");
        };
        prop_assert!(pattern.starts_with('%'));
        prop_assert!(pattern.ends_with('%'));
        prop_assert_eq!(unescape(body(pattern, true, true)), input);
    }

    #[test]
    fn wildcard_characters_never_survive_unescaped(input in ".*") {
        let plan = build_contains_query(&input);
        let rendered = PgRenderer.render_list(&plan).unwrap();
        let PgBindValue::Scalar(ScalarValue::Text(pattern)) = &rendered.binds[0] else {
            panic!("expected a text pattern bind");
        };
        let inner = body(pattern, true, true);
        // Every `%` or `_` in the body must be immediately preceded by a
        // backslash, and the body must never end in a dangling escape.
        let mut escaped = false;
        for character in inner.chars() {
            if escaped {
                prop_assert!(matches!(character, '%' | '_' | '\\'), "unexpected escape of {character:?}");
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else {
                prop_assert!(character != '%' && character != '_', "unescaped wildcard {character:?}");
            }
        }
        prop_assert!(!escaped, "dangling trailing escape in {pattern:?}");
    }

    #[test]
    fn the_sql_text_never_carries_user_input(input in "[\\x{4e00}-\\x{9fff}%;\\x01-\\x1f]{1,24}") {
        // The alphabet is disjoint from every character in the structural SQL
        // skeleton, so any occurrence is proof the value was concatenated.
        let plan = build_contains_query(&input);
        let rendered = PgRenderer.render_list(&plan).unwrap();
        prop_assert!(
            !rendered.sql.contains(input.as_str()),
            "input {input:?} leaked into SQL: {}",
            rendered.sql
        );
    }

    #[test]
    fn warm_cache_hits_reescape_identically_to_cold_renders(input in ".*") {
        let cache = QueryShapeCache::new(4).unwrap();
        // Prime the template with a different value of the same shape.
        let warm = build_contains_query("primer");
        let (cold_rendered, hit) = cache.render_list(&warm).unwrap();
        prop_assert!(!hit);
        prop_assert_eq!(
            &cold_rendered.binds[0],
            &PgBindValue::Scalar(ScalarValue::Text("%primer%".to_owned()))
        );

        let plan = build_contains_query(&input);
        let (cached, hit) = cache.render_list(&plan).unwrap();
        prop_assert!(hit);
        let direct = PgRenderer.render_list(&plan).unwrap();
        prop_assert_eq!(cached.sql, direct.sql.clone());
        prop_assert_eq!(cached.binds, direct.binds.clone());
        prop_assert_eq!(cached.shape_id, direct.shape_id);
    }

    #[test]
    fn prefix_operator_anchors_exactly_one_wildcard_side(input in ".*") {
        let policy = QueryPolicy::default();
        let expression = FilterExpr::starts_with(
            FieldRef::<User, String, ScalarKind>::new(FieldId(1)),
            input.clone(),
        )
        .unwrap();
        let query = QueryBuilder::<User>::new(&policy)
            .filter(expression)
            .build()
            .unwrap();
        let plan =
            QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap();
        let rendered = PgRenderer.render_list(&plan).unwrap();
        let PgBindValue::Scalar(ScalarValue::Text(pattern)) = &rendered.binds[0] else {
            panic!("expected a text pattern bind");
        };
        if !input.is_empty() {
            prop_assert!(!pattern.starts_with('%'), "{pattern:?}");
        }
        prop_assert!(pattern.ends_with('%'), "{pattern:?}");
        prop_assert_eq!(unescape(body(pattern, false, true)), input);
    }

    #[test]
    fn suffix_operator_patterns_round_trip_through_the_param_pipeline(input in ".*") {
        let policy = QueryPolicy::default();
        let raw = RawParams::from_entries(
            [
                ("name".to_owned(), input.clone()),
                ("name-op".to_owned(), "ew".to_owned()),
            ],
            policy.limits(),
        )
        .unwrap();
        let query = ParamParser::new(&policy)
            .unwrap()
            .parse::<User>(&raw)
            .unwrap();
        let plan =
            QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap();
        let rendered = PgRenderer.render_list(&plan).unwrap();
        prop_assert!(rendered.sql.contains("u.name LIKE $1 ESCAPE '\\'"), "{}", rendered.sql);
        let PgBindValue::Scalar(ScalarValue::Text(pattern)) = &rendered.binds[0] else {
            panic!("expected a text pattern bind");
        };
        prop_assert!(pattern.starts_with('%'), "{pattern:?}");
        prop_assert_eq!(unescape(body(pattern, true, false)), input);
    }
}

#[test]
fn empty_inputs_produce_pure_wildcard_patterns() {
    let plan = build_contains_query("");
    let rendered = PgRenderer.render_list(&plan).unwrap();
    assert_eq!(
        rendered.binds[0],
        PgBindValue::Scalar(ScalarValue::Text("%".repeat(2)))
    );
}
