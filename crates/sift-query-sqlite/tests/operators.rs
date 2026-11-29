extern crate sift_query_core as sift_query;

use sift_query_core::{RawParams, RowValue, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::SqliteSiftQuery;

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "items", default_order = "id:asc", stable_order = "id:asc")]
struct Item {
    #[search_field(column = "id", sortable, operators = [Eq, Ne, Gt, Ge, Lt, Le, Between, NotBetween, InList, NotIn, AlwaysTrue, AlwaysFalse])]
    id: i64,
    #[search_field(column = "score", operators = [Eq, Ne, Gt, Ge, Lt, Le, Between, NotBetween, InList, NotIn])]
    score: i32,
    #[search_field(column = "name", sortable, operators = [Eq, Ne, StartWith, EndWith, Contain, OrLike, NotLike])]
    name: String,
    #[search_field(column = "nick", operators = [Eq, Ne, IsNull, NotNull, Empty, NotEmpty])]
    nick: Option<String>,
}

async fn fixture() -> SqliteSiftQuery {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query(
        "CREATE TABLE items (id INTEGER NOT NULL, score INTEGER NOT NULL, name TEXT NOT NULL, nick TEXT)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO items (id, score, name, nick) VALUES
            (1, 10, 'apple', 'ap'),
            (2, 20, 'Banana', NULL),
            (3, 30, 'Cherry', ''),
            (4, 40, 'date', 'da'),
            (5, 50, 'a_c', NULL),
            (6, 60, 'a%c', 'pct'),
            (7, 60, 'axc', NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    SqliteSiftQuery::new(pool)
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

async fn total(search: &SqliteSiftQuery, raw: &str) -> i64 {
    let query = search
        .parse::<Item>(&RawParams::parse(raw).unwrap())
        .unwrap();
    search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap()
        .total_count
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
async fn comparison_operators_match_expected_rows() {
    let search = fixture().await;
    assert_eq!(ids(&search, "score=30").await, vec![3]);
    assert_eq!(
        ids(&search, "score=30&score-op=ne").await,
        vec![1, 2, 4, 5, 6, 7]
    );
    assert_eq!(ids(&search, "score=30&score-op=gt").await, vec![4, 5, 6, 7]);
    assert_eq!(
        ids(&search, "score=30&score-op=ge").await,
        vec![3, 4, 5, 6, 7]
    );
    assert_eq!(ids(&search, "score=30&score-op=lt").await, vec![1, 2]);
    assert_eq!(ids(&search, "score=30&score-op=le").await, vec![1, 2, 3]);
}

#[tokio::test]
async fn between_and_not_between_use_indexed_values() {
    let search = fixture().await;
    assert_eq!(
        ids(&search, "score-op=bt&score-0=20&score-1=40").await,
        vec![2, 3, 4]
    );
    assert_eq!(
        ids(&search, "score-op=nb&score-0=20&score-1=40").await,
        vec![1, 5, 6, 7]
    );
    // Boundaries are inclusive on both ends.
    assert_eq!(
        ids(&search, "score-op=bt&score-0=10&score-1=10").await,
        vec![1]
    );
}

#[tokio::test]
async fn in_list_and_not_in_accept_repeated_and_indexed_values() {
    let search = fixture().await;
    assert_eq!(
        ids(&search, "score=10&score=30&score=50&score-op=il").await,
        vec![1, 3, 5]
    );
    assert_eq!(
        ids(&search, "score=10&score=30&score-op=ni").await,
        vec![2, 4, 5, 6, 7]
    );
    assert_eq!(
        ids(&search, "score-op=il&score-0=20&score-1=60").await,
        vec![2, 6, 7]
    );
    // A single value is valid for the list operators.
    assert_eq!(ids(&search, "score=10&score-op=il").await, vec![1]);
}

#[tokio::test]
async fn null_operators_distinguish_null_and_present_values() {
    let search = fixture().await;
    assert_eq!(ids(&search, "nick-op=nl").await, vec![2, 5, 7]);
    assert_eq!(ids(&search, "nick-op=nn").await, vec![1, 3, 4, 6]);
}

#[tokio::test]
async fn empty_matches_null_or_empty_string() {
    let search = fixture().await;
    assert_eq!(ids(&search, "nick-op=ey").await, vec![2, 3, 5, 7]);
    assert_eq!(ids(&search, "nick-op=ny").await, vec![1, 4, 6]);
}

#[tokio::test]
async fn eq_and_ne_exclude_null_rows_and_ic_controls_case() {
    let search = fixture().await;
    // Plain equality is case-sensitive in SQLite.
    assert_eq!(ids(&search, "nick=ap").await, vec![1]);
    assert_eq!(ids(&search, "nick=AP").await, Vec::<i64>::new());
    assert_eq!(ids(&search, "nick=AP&nick-ic=true").await, vec![1]);
    // NOT EQUAL never matches rows where the column is NULL.
    assert_eq!(ids(&search, "nick=ap&nick-op=ne").await, vec![3, 4, 6]);
    assert_eq!(
        ids(&search, "nick=AP&nick-op=ne&nick-ic=true").await,
        vec![3, 4, 6]
    );
}

#[tokio::test]
async fn like_operators_match_prefix_suffix_and_substring() {
    let search = fixture().await;
    // SQLite LIKE is ASCII case-insensitive regardless of -ic.
    assert_eq!(ids(&search, "name=a&name-op=sw").await, vec![1, 5, 6, 7]);
    assert_eq!(ids(&search, "name=a&name-op=ew").await, vec![2]);
    assert_eq!(ids(&search, "name=err&name-op=ct").await, vec![3]);
    assert_eq!(ids(&search, "name=an&name-op=ct").await, vec![2]);
}

#[tokio::test]
async fn like_operators_escape_underscore_and_percent_literals() {
    let search = fixture().await;
    // '_' must match literally, not act as a single-character wildcard.
    assert_eq!(ids(&search, "name=a_c&name-op=sw").await, vec![5]);
    assert_eq!(
        ids(&search, &format!("name={}&name-op=ct", enc("a_c"))).await,
        vec![5]
    );
    // '%' must match literally, not act as a multi-character wildcard.
    assert_eq!(
        ids(&search, &format!("name={}&name-op=ct", enc("a%c"))).await,
        vec![6]
    );
    assert_eq!(
        ids(&search, &format!("name={}&name-op=sw", enc("a%"))).await,
        vec![6]
    );
}

#[tokio::test]
async fn not_like_negates_matches() {
    let search = fixture().await;
    assert_eq!(
        ids(&search, "name=apple&name-op=nk").await,
        vec![2, 3, 4, 5, 6, 7]
    );
    assert_eq!(
        ids(&search, "name=cherry&name-op=nk").await,
        vec![1, 2, 4, 5, 6, 7]
    );
}

#[tokio::test]
async fn or_like_matches_rows_matching_any_pattern() {
    let search = fixture().await;
    // Wildcard-free patterns behave like equality alternatives; each row
    // matching any pattern is returned exactly once.
    assert_eq!(
        ids(&search, "name=apple&name=date&name-op=ol").await,
        vec![1, 4]
    );
    // A single pattern is still valid.
    assert_eq!(ids(&search, "name=banana&name-op=ol").await, vec![2]);
}

#[tokio::test]
async fn always_true_and_always_false_short_circuit_results() {
    let search = fixture().await;
    assert_eq!(total(&search, "id-op=at").await, 7);
    assert_eq!(total(&search, "id-op=af").await, 0);
    // AlwaysFalse composes with other conditions and still yields nothing.
    assert_eq!(total(&search, "id-op=af&score=10").await, 0);
}

#[tokio::test]
async fn sqlite_ne_comparison_never_matches_null_columns() {
    let search = fixture().await;
    // Documents SQLite NULL semantics: `nick <> 'zz'` excludes NULL rows.
    assert_eq!(ids(&search, "nick=zz&nick-op=ne").await, vec![1, 3, 4, 6]);
}

#[tokio::test]
async fn null_values_round_trip_through_map_results() {
    let search = fixture().await;
    let query = search
        .parse::<Item>(&RawParams::parse("id=2").unwrap())
        .unwrap();
    let page = search
        .search_map::<Item>(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(page.data.len(), 1);
    assert_eq!(page.data[0]["nick"], RowValue::Null);
    assert_eq!(page.data[0]["name"], RowValue::Text("Banana".to_owned()));
}
