extern crate sift_query_core as sift_query;

use sift_query_core::{FieldId, FieldRef, RawParams, ScalarKind, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::SqliteSiftQuery;

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "docs", default_order = "id:asc", stable_order = "id:asc")]
struct Doc {
    #[search_field(column = "id", sortable, operators = [Eq, InList])]
    id: i64,
    #[search_field(column = "tenant", operators = [Eq, InList])]
    tenant: i32,
    #[search_field(column = "score", operators = [Eq, Ge, Lt])]
    score: i32,
    #[search_field(column = "title", operators = [Eq, StartWith])]
    title: String,
}

async fn fixture() -> SqliteSiftQuery {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query(
        "CREATE TABLE docs (id INTEGER NOT NULL, tenant INTEGER NOT NULL, score INTEGER NOT NULL, title TEXT NOT NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO docs (id, tenant, score, title) VALUES
            (1, 1, 10, 'alpha'), (2, 1, 20, 'beta'), (3, 1, 30, 'gamma'),
            (4, 2, 40, 'alpha two'), (5, 2, 50, 'beta two')",
    )
    .execute(&pool)
    .await
    .unwrap();
    SqliteSiftQuery::new(pool)
}

async fn ids(search: &SqliteSiftQuery, raw: &str) -> Vec<i64> {
    let query = search
        .parse::<Doc>(&RawParams::parse(raw).unwrap())
        .unwrap();
    search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap()
        .data
        .iter()
        .map(|doc| doc.id)
        .collect()
}

fn enc(value: &str) -> String {
    use std::fmt::Write as _;
    let mut output = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(char::from(byte));
        } else {
            let _ = write!(output, "%{byte:02X}");
        }
    }
    output
}

#[tokio::test]
async fn conditions_on_distinct_fields_combine_with_and() {
    let search = fixture().await;
    assert_eq!(
        ids(&search, "tenant=1&score=15&score-op=ge").await,
        vec![2, 3]
    );
    assert_eq!(
        ids(&search, "tenant=1&title=al&title-op=sw").await,
        vec![1]
    );
}

#[tokio::test]
async fn group_expression_or_branches_combine_results() {
    let search = fixture().await;
    // (tenant=1 AND score>=20) OR (tenant=2)
    let raw = format!(
        "a.tenant=1&a.score=20&a.score-op=ge&b.tenant=2&gexpr={}",
        enc("a | b")
    );
    assert_eq!(ids(&search, &raw).await, vec![2, 3, 4, 5]);
}

#[tokio::test]
async fn group_expression_parentheses_and_and_composition() {
    let search = fixture().await;
    // (tenant=1) AND ((score>=20) OR (title starts with 'alpha'))
    let raw = format!(
        "a.tenant=1&b.score=20&b.score-op=ge&c.tenant=2&c.title=al&c.title-op=sw&gexpr={}",
        enc("a & (b | c)")
    );
    assert_eq!(ids(&search, &raw).await, vec![2, 3]);
}

#[tokio::test]
async fn root_conditions_and_group_conditions_are_anded_together() {
    let search = fixture().await;
    // Root condition tenant=1 is ANDed with the group, whose own conditions
    // (score>=20 AND title 'beta*') combine with AND as well.
    let raw = "tenant=1&a.score=20&a.score-op=ge&a.title=be&a.title-op=sw&gexpr=a".to_owned();
    assert_eq!(ids(&search, &raw).await, vec![2]);
}

#[tokio::test]
async fn server_scope_restricts_rows_independently_of_user_query() {
    let search = fixture().await;
    let scope = ServerScope::<Doc>::new()
        .eq(FieldRef::<Doc, i32, ScalarKind>::new(FieldId(1)), 1_i32)
        .build()
        .unwrap();
    let query = search
        .parse::<Doc>(&RawParams::parse("size=50").unwrap())
        .unwrap();
    let page = search.search(&query, &scope).await.unwrap();
    assert_eq!(page.total_count, 3);
    assert_eq!(
        page.data.iter().map(|doc| doc.id).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
}

#[tokio::test]
async fn server_scope_any_composes_alternatives() {
    let search = fixture().await;
    let tenant_one = ServerScope::<Doc>::new()
        .eq(FieldRef::<Doc, i32, ScalarKind>::new(FieldId(1)), 1_i32)
        .build()
        .unwrap();
    let high_scores = ServerScope::<Doc>::new()
        .ge(FieldRef::<Doc, i32, ScalarKind>::new(FieldId(2)), 50_i32)
        .build()
        .unwrap();
    let scope = ServerScope::any([tenant_one, high_scores]).unwrap();
    let query = search
        .parse::<Doc>(&RawParams::parse("size=50").unwrap())
        .unwrap();
    let page = search.search(&query, &scope).await.unwrap();
    assert_eq!(
        page.data.iter().map(|doc| doc.id).collect::<Vec<_>>(),
        vec![1, 2, 3, 5]
    );
}

#[tokio::test]
async fn server_scope_all_intersects_scopes() {
    let search = fixture().await;
    let tenant_two = ServerScope::<Doc>::new()
        .eq(FieldRef::<Doc, i32, ScalarKind>::new(FieldId(1)), 2_i32)
        .build()
        .unwrap();
    let low_scores = ServerScope::<Doc>::new()
        .lt(FieldRef::<Doc, i32, ScalarKind>::new(FieldId(2)), 50_i32)
        .build()
        .unwrap();
    let scope = ServerScope::all([tenant_two, low_scores]).unwrap();
    let query = search
        .parse::<Doc>(&RawParams::parse("size=50").unwrap())
        .unwrap();
    let page = search.search(&query, &scope).await.unwrap();
    assert_eq!(
        page.data.iter().map(|doc| doc.id).collect::<Vec<_>>(),
        vec![4]
    );
}

#[tokio::test]
async fn authorized_search_applies_scope_from_context() {
    let search = fixture().await;
    let provider = |tenant: &i32| {
        ServerScope::<Doc>::new()
            .eq(
                FieldRef::<Doc, i32, ScalarKind>::new(FieldId(1)),
                *tenant,
            )
            .build()
    };
    let page = search
        .search_authorized(
            &RawParams::parse("size=50").unwrap(),
            &2_i32,
            &provider,
        )
        .await
        .unwrap();
    assert_eq!(
        page.data.iter().map(|doc| doc.id).collect::<Vec<_>>(),
        vec![4, 5]
    );
    let count = search
        .count_authorized(
            &RawParams::parse("size=50").unwrap(),
            &1_i32,
            &provider,
        )
        .await
        .unwrap();
    assert_eq!(count, 3);
}

#[tokio::test]
async fn in_list_server_scope_limits_to_tenant_set() {
    let search = fixture().await;
    let scope = ServerScope::<Doc>::new()
        .in_list(
            FieldRef::<Doc, i32, ScalarKind>::new(FieldId(1)),
            [2_i32],
        )
        .build()
        .unwrap();
    // User filter applies on top of the server scope.
    let query = search
        .parse::<Doc>(&RawParams::parse("title=be&title-op=sw").unwrap())
        .unwrap();
    let page = search.search(&query, &scope).await.unwrap();
    assert_eq!(
        page.data.iter().map(|doc| doc.id).collect::<Vec<_>>(),
        vec![5]
    );
}
