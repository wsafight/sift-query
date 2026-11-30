//! Reproduction for the template-cache LIKE bind corruption: a cold render
//! binds NotLike/OrLike patterns raw, but cache-hit rebuilds pass them through
//! `like_pattern`, which escapes `%`/`_`. The second execution of the same
//! query shape silently returns different rows.

extern crate sift_query_core as sift_query;

use sift_query_core::{RawParams, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::SqliteSiftQuery;

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "items", default_order = "id:asc", stable_order = "id:asc")]
struct Item {
    #[search_field(column = "id", sortable, operators = [Eq])]
    id: i64,
    #[search_field(column = "name", operators = [OrLike, NotLike])]
    name: String,
}

async fn fixture() -> SqliteSiftQuery {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE items (id INTEGER NOT NULL, name TEXT NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO items (id, name) VALUES
            (1, 'error happened'),
            (2, 'all fine'),
            (3, 'err or typo')",
    )
    .execute(&pool)
    .await
    .unwrap();
    SqliteSiftQuery::new(pool)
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

async fn ids(search: &SqliteSiftQuery, raw: &str) -> Vec<i64> {
    let query = search
        .parse::<Item>(&RawParams::parse(raw).unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    page.data.iter().map(|item| item.id).collect()
}

#[tokio::test]
async fn not_like_with_percent_is_consistent_across_cache_hits() {
    let search = fixture().await;
    let raw = format!("name={}&name-op=nk", enc("%err%"));
    // The % wildcards are part of the user pattern for NotLike; every
    // execution of the same query shape must return the same rows.
    let first = ids(&search, &raw).await;
    let second = ids(&search, &raw).await;
    let third = ids(&search, &raw).await;
    assert_eq!(first, second, "cache hit changed NotLike results");
    assert_eq!(second, third, "cache hit changed NotLike results");
}

#[tokio::test]
async fn or_like_with_percent_is_consistent_across_cache_hits() {
    let search = fixture().await;
    let raw = format!("name={}&name-op=ol", enc("%error%"));
    let first = ids(&search, &raw).await;
    let second = ids(&search, &raw).await;
    assert_eq!(first, second, "cache hit changed OrLike results");
}

#[tokio::test]
async fn instance_shape_cache_clears_and_stays_isolated() {
    let first_exec = fixture().await;
    let second_exec = fixture().await;
    let raw = format!("name={}&name-op=nk", enc("%err%"));

    let before = ids(&first_exec, &raw).await;
    let other_before = ids(&second_exec, &raw).await;
    assert_eq!(before, other_before);

    first_exec.clear_shape_cache();

    let after = ids(&first_exec, &raw).await;
    let other_after = ids(&second_exec, &raw).await;
    assert_eq!(before, after);
    assert_eq!(other_before, other_after);
}
