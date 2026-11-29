//! Verifies server-declared multi-table queries: entities may join tables in
//! their `from` clause and expose computed (expression) columns as ordinary
//! filterable, selectable, and sortable fields. These tests pin the semantics
//! that the query cookbook documents, including the one-to-many fan-out
//! behaviour of COUNT and pagination.
extern crate sift_query_core as sift_query;

use sift_query_core::{RawParams, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::SqliteSiftQuery;

/// A user directory joined to orders. `full_name` is a computed expression
/// column declared entirely server-side; clients filter and sort it like any
/// scalar field.
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(
    from = "users u JOIN orders o ON o.user_id = u.id",
    default_order = "id:asc",
    stable_order = "id:asc"
)]
struct UserOrder {
    #[search_field(column = "u.id", sortable, operators = [Eq, InList])]
    id: i64,
    #[search_field(
        column = "u.first || ' ' || u.last",
        operators = [Eq, StartWith, Contain]
    )]
    full_name: String,
    #[search_field(column = "u.city", operators = [Eq, InList])]
    city: String,
    #[search_field(column = "o.total", operators = [Eq, Ge, Le, Between])]
    order_total: i64,
}

async fn fixture() -> SqliteSiftQuery {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE users (id INTEGER PRIMARY KEY, first TEXT NOT NULL, last TEXT NOT NULL, city TEXT NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, total INTEGER NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO users (id, first, last, city) VALUES (1, 'Ada', 'Lov', 'London'), (2, 'Grace', 'Hop', 'NYC')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO orders (id, user_id, total) VALUES (1, 1, 100), (2, 1, 200), (3, 2, 50)")
        .execute(&pool)
        .await
        .unwrap();
    SqliteSiftQuery::new(pool)
}

#[tokio::test]
async fn joined_entity_filters_sorts_and_pages_across_tables() {
    let search = fixture().await;
    // Filter by the computed expression column.
    let query = search
        .parse::<UserOrder>(&RawParams::parse("full_name=A&full_name-op=sw").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(page.total_count, 2);
    assert!(
        page.data
            .iter()
            .all(|row| row.full_name.starts_with('A'))
    );

    // Filter by a column that only exists on the joined table.
    let query = search
        .parse::<UserOrder>(&RawParams::parse("order_total-op=ge&order_total=150").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(page.total_count, 1);
    assert_eq!(page.data[0].order_total, 200);

    // Combined cross-table conditions.
    let query = search
        .parse::<UserOrder>(&RawParams::parse("city=London&order_total=100").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(page.total_count, 1);
    assert_eq!(page.data[0].city, "London");
    assert_eq!(page.data[0].full_name, "Ada Lov");
}

#[tokio::test]
async fn one_to_many_join_counts_joined_rows_and_pages_them() {
    let search = fixture().await;
    // The COUNT reflects joined rows, not distinct users: user 1 owns two
    // orders, so the directory reports three rows for two users. This is the
    // documented fan-out contract for one-to-many joins.
    let query = search
        .parse::<UserOrder>(&RawParams::parse("").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(page.total_count, 3);
    assert_eq!(page.data.len(), 3);

    // Map targets expose the computed column under its public name.
    let page = search
        .search_map(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(
        page.data[0]["full_name"],
        sift_query::RowValue::Text("Ada Lov".to_owned())
    );
}
