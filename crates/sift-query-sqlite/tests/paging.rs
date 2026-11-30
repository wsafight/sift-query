extern crate sift_query_core as sift_query;

use sift_query_core::{CursorCodec, QueryPolicy, RawParams, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::{SearchError, SqliteExecutionPolicy, SqliteSiftQuery};

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "events", default_order = "id:asc", stable_order = "id:asc")]
struct Event {
    #[search_field(column = "id", sortable, operators = [Eq, Ge])]
    id: i64,
    #[search_field(column = "day", sortable, operators = [Eq])]
    day: i32,
    #[search_field(column = "label", sortable, operators = [Eq])]
    label: String,
}

async fn fixture() -> SqliteSiftQuery {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query(
        "CREATE TABLE events (id INTEGER NOT NULL, day INTEGER NOT NULL, label TEXT NOT NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    // Ten rows with duplicate `day` values to exercise composite sort cursors.
    sqlx::query(
        "INSERT INTO events (id, day, label) VALUES
            (1, 1, 'a'), (2, 1, 'b'), (3, 2, 'c'), (4, 2, 'd'), (5, 3, 'e'),
            (6, 3, 'f'), (7, 4, 'g'), (8, 4, 'h'), (9, 5, 'i'), (10, 5, 'j')",
    )
    .execute(&pool)
    .await
    .unwrap();
    SqliteSiftQuery::new(pool)
}

fn cursor_search(pool_search: SqliteSiftQuery) -> SqliteSiftQuery {
    let policy = QueryPolicy::default().with_cursor_codec(CursorCodec::new([9_u8; 32]).unwrap());
    pool_search.with_policy(policy, SqliteExecutionPolicy::default())
}

#[tokio::test]
async fn offset_paging_walks_page_boundaries_without_overlap() {
    let search = fixture().await;
    let mut collected = Vec::new();
    for page_number in 1..=3 {
        let query = search
            .parse::<Event>(&RawParams::parse(&format!("page={page_number}&size=4")).unwrap())
            .unwrap();
        let page = search
            .search(&query, &ServerScope::unrestricted())
            .await
            .unwrap();
        assert_eq!(page.total_count, 10);
        collected.extend(page.data.iter().map(|event| event.id));
    }
    assert_eq!(collected, (1..=10).collect::<Vec<_>>());

    // A page past the end is empty but keeps the total count.
    let query = search
        .parse::<Event>(&RawParams::parse("page=3&size=5").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert!(page.data.is_empty());
    assert_eq!(page.total_count, 10);
}

#[tokio::test]
async fn window_count_paging_returns_rows_and_total_in_one_query_and_falls_back_when_empty() {
    let search = fixture().await.with_policy(
        QueryPolicy::default(),
        SqliteExecutionPolicy::default().with_window_count(true),
    );
    let mut collected = Vec::new();
    for page_number in 1..=3 {
        let query = search
            .parse::<Event>(&RawParams::parse(&format!("page={page_number}&size=4")).unwrap())
            .unwrap();
        let page = search
            .search(&query, &ServerScope::unrestricted())
            .await
            .unwrap();
        assert_eq!(page.total_count, 10);
        collected.extend(page.data.iter().map(|event| event.id));
    }
    assert_eq!(collected, (1..=10).collect::<Vec<_>>());

    // A page past the end falls back to COUNT(*) and still preserves total_count.
    let past_end = search
        .parse::<Event>(&RawParams::parse("page=4&size=5").unwrap())
        .unwrap();
    let page = search
        .search(&past_end, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert!(page.data.is_empty());
    assert_eq!(page.total_count, 10);
}

#[tokio::test]
async fn offset_parameter_skips_rows_within_a_page() {
    let search = fixture().await;
    let query = search
        .parse::<Event>(&RawParams::parse("offset=7&size=10").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(
        page.data.iter().map(|event| event.id).collect::<Vec<_>>(),
        vec![8, 9, 10]
    );
}

#[tokio::test]
async fn explicit_sort_reorders_pages_descending() {
    let search = fixture().await;
    let query = search
        .parse::<Event>(&RawParams::parse("sort=id&order=desc&size=3&page=2").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(
        page.data.iter().map(|event| event.id).collect::<Vec<_>>(),
        vec![7, 6, 5]
    );
}

#[tokio::test]
async fn cursor_pagination_collects_all_rows_with_no_dupes_or_gaps() {
    let search = cursor_search(fixture().await);
    let mut collected = Vec::new();
    let mut cursor = String::new();
    loop {
        let raw = RawParams::parse(&format!("sort=id&order=asc&size=3&cursor={cursor}")).unwrap();
        let query = search.parse::<Event>(&raw).unwrap();
        let page = search
            .search_cursor(&query, &ServerScope::unrestricted())
            .await
            .unwrap();
        collected.extend(page.data.iter().map(|event| event.id));
        if let Some(next) = page.next_cursor {
            assert!(page.has_more);
            cursor = next;
        } else {
            assert!(!page.has_more);
            break;
        }
    }
    assert_eq!(collected, (1..=10).collect::<Vec<_>>());
}

#[tokio::test]
async fn cursor_pagination_descending_covers_all_rows() {
    let search = cursor_search(fixture().await);
    let mut collected = Vec::new();
    let mut cursor = String::new();
    loop {
        let raw = RawParams::parse(&format!("sort=id&order=desc&size=4&cursor={cursor}")).unwrap();
        let query = search.parse::<Event>(&raw).unwrap();
        let page = search
            .search_cursor(&query, &ServerScope::unrestricted())
            .await
            .unwrap();
        collected.extend(page.data.iter().map(|event| event.id));
        match page.next_cursor {
            Some(next) => cursor = next,
            None => break,
        }
    }
    assert_eq!(collected, (1..=10).rev().collect::<Vec<_>>());
}

#[tokio::test]
async fn cursor_pagination_supports_composite_sort_with_duplicate_keys() {
    let search = cursor_search(fixture().await);
    // `day` has duplicate values; the stable `id` tiebreaker keeps pages exact.
    let mut collected = Vec::new();
    let mut cursor = String::new();
    loop {
        let raw = RawParams::parse(&format!("sort=day&order=asc&size=3&cursor={cursor}")).unwrap();
        let query = search.parse::<Event>(&raw).unwrap();
        let page = search
            .search_cursor(&query, &ServerScope::unrestricted())
            .await
            .unwrap();
        collected.extend(page.data.iter().map(|event| event.id));
        match page.next_cursor {
            Some(next) => cursor = next,
            None => break,
        }
    }
    assert_eq!(collected, (1..=10).collect::<Vec<_>>());
}

#[tokio::test]
async fn cursor_page_over_empty_result_set_is_terminal() {
    let search = cursor_search(fixture().await);
    let raw = RawParams::parse("id=999&size=3&cursor=").unwrap();
    let query = search.parse::<Event>(&raw).unwrap();
    let page = search
        .search_cursor(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert!(page.data.is_empty());
    assert!(!page.has_more);
    assert!(page.next_cursor.is_none());
}

#[tokio::test]
async fn search_cursor_rejects_non_cursor_paging_mode() {
    let search = cursor_search(fixture().await);
    let raw = RawParams::parse("size=3").unwrap();
    let query = search.parse::<Event>(&raw).unwrap();
    let Err(error) = search
        .search_cursor(&query, &ServerScope::unrestricted())
        .await
    else {
        panic!("search_cursor must reject offset paging")
    };
    assert!(matches!(error, SearchError::Param(_)));
}

#[tokio::test]
async fn tampered_cursor_token_fails_to_parse() {
    let search = cursor_search(fixture().await);
    let raw = RawParams::parse("sort=id&order=asc&size=3&cursor=").unwrap();
    let query = search.parse::<Event>(&raw).unwrap();
    let first = search
        .search_cursor(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    let mut tampered = first.next_cursor.unwrap();
    let replace_at = tampered.len() / 2;
    let replacement = if tampered.as_bytes()[replace_at] == b'a' {
        'b'
    } else {
        'a'
    };
    tampered.replace_range(replace_at..=replace_at, &replacement.to_string());
    assert!(
        search
            .parse::<Event>(
                &RawParams::parse(&format!("sort=id&order=asc&size=3&cursor={tampered}")).unwrap()
            )
            .is_err(),
        "a tampered cursor must fail integrity validation"
    );
}

#[tokio::test]
async fn cursor_requires_configured_codec() {
    // Without a cursor codec in the policy, cursor params are rejected.
    let search = fixture().await;
    assert!(
        search
            .parse::<Event>(&RawParams::parse("size=3&cursor=").unwrap())
            .is_err()
    );
}

#[tokio::test]
async fn search_list_returns_rows_up_to_page_size() {
    let search = fixture().await;
    let query = search
        .parse::<Event>(&RawParams::parse("size=4").unwrap())
        .unwrap();
    let rows = search
        .search_list(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(
        rows.iter().map(|event| event.id).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
}

#[tokio::test]
async fn count_reflects_filters_without_paging() {
    let search = fixture().await;
    let query = search
        .parse::<Event>(&RawParams::parse("day=2&size=1").unwrap())
        .unwrap();
    let count = search
        .count(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(count, 2);
}
