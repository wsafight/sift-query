extern crate sift_query_core as sift_query;

use futures_util::StreamExt;
use sift_query::{
    CursorValue, PagingMode, QueryBuilder, QueryPlan, QueryPolicy, QueryTarget, ServerScope,
    SortOrder,
};
use sift_query_derive::SearchEntity;
use sift_query_sqlx_common::{
    CursorPage, Page, ScanPolicy, SearchError, TimeoutStage, bound_scan, cursor_page_size,
    entity_cursor, map_cursor, scan_plan,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

#[derive(Debug, SearchEntity)]
#[search_entity(stable_order = "id:asc", default_order = "id:asc")]
struct Item {
    #[search_field(sortable, operators = [Eq, InList])]
    id: i64,
    #[search_field(sortable, operators = [Eq])]
    name: String,
}

fn plan_with(
    paging: impl FnOnce(QueryBuilder<'_, Item>) -> QueryBuilder<'_, Item>,
) -> QueryPlan<Item> {
    let policy = QueryPolicy::default();
    let query = paging(QueryBuilder::<Item>::new(&policy)).build().unwrap();
    QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedList).unwrap()
}

fn simple_plan() -> QueryPlan<Item> {
    plan_with(|builder| builder)
}

#[test]
fn empty_pages_have_no_continuation() {
    let page: Page<u8> = Page::empty();
    assert_eq!(page.data, [] as [u8; 0]);
    assert_eq!(page.total_count, 0);
    assert_eq!(
        page.summaries,
        [] as [sift_query_sqlx_common::SummaryValue; 0]
    );
    assert!(page.next_cursor.is_none());
    let cursor_page: CursorPage<u8> = CursorPage::empty();
    assert_eq!(cursor_page.data, [] as [u8; 0]);
    assert!(cursor_page.next_cursor.is_none());
    assert!(!cursor_page.has_more);
}

#[test]
fn scan_policy_validate_rejects_degenerate_budgets() {
    let base = ScanPolicy::default();
    assert!(base.validate().is_ok());
    for policy in [
        base.with_max_rows(0),
        base.with_max_rows(u32::MAX),
        base.with_batch_size(0),
        base.with_batch_size(16_385),
        base.with_timeout(Duration::ZERO),
    ] {
        assert!(policy.validate().is_err(), "{policy:?} must be rejected");
    }
    assert!(base.with_batch_size(16_384).validate().is_ok());
    assert!(
        base.with_timeout(Duration::from_nanos(1))
            .validate()
            .is_ok()
    );
    assert_eq!(ScanPolicy::default().max_rows, 10_000);
}

#[test]
fn scan_plan_rejects_explicit_user_paging() {
    let plan = plan_with(|builder| builder.page(2, 10));
    let error = scan_plan(plan, ScanPolicy::default()).unwrap_err();
    assert!(matches!(error, SearchError::Param(_)));

    let plan = plan_with(|builder| builder.offset(5, 10));
    assert!(scan_plan(plan, ScanPolicy::default()).is_err());
}

#[test]
fn scan_plan_rewrites_paging_to_a_single_bounded_fetch() {
    let plan = scan_plan(
        simple_plan(),
        ScanPolicy::default()
            .with_max_rows(50)
            .with_batch_size(10)
            .with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(plan.paging.size, 51, "size is max_rows + 1 probe");
    assert_eq!(plan.paging.offset, 0);
    assert!(matches!(plan.paging.mode, PagingMode::Page { page: 1 }));
}

#[test]
fn cursor_page_size_requires_cursor_mode_and_bumps_size() {
    // Non-cursor paging is rejected.
    let mut plan = simple_plan();
    assert!(cursor_page_size(&mut plan).is_err());

    // Cursor paging mode bumps the requested size by one.
    let mut plan = simple_plan();
    plan.paging.mode = PagingMode::Cursor(None);
    plan.paging.size = 20;
    let original = cursor_page_size(&mut plan).unwrap();
    assert_eq!(original, 20);
    assert_eq!(plan.paging.size, 21);
}

#[test]
fn cursor_helpers_short_circuit_without_cursor_mode_or_row() {
    let policy = QueryPolicy::default();
    let plan = simple_plan();
    let row = Item {
        id: 1,
        name: "a".to_owned(),
    };
    assert_eq!(entity_cursor(&policy, &plan, Some(&row)).unwrap(), None);
    assert_eq!(map_cursor(&policy, &plan, None).unwrap(), None);

    let mut cursor_plan = simple_plan();
    cursor_plan.paging.mode = PagingMode::Cursor(None);
    // Without a last row there is nothing to encode.
    assert_eq!(entity_cursor(&policy, &cursor_plan, None).unwrap(), None);
    assert_eq!(map_cursor(&policy, &cursor_plan, None).unwrap(), None);
}

#[test]
fn cursor_helpers_require_a_configured_codec() {
    let policy = QueryPolicy::default();
    let mut plan = simple_plan();
    plan.paging.mode = PagingMode::Cursor(None);
    let row = Item {
        id: 3,
        name: "x".to_owned(),
    };
    assert!(entity_cursor(&policy, &plan, Some(&row)).is_err());
    let mut map = sift_query_sqlx_common::RowMap::new();
    map.insert("id".to_owned(), sift_query::RowValue::I64(3));
    assert!(map_cursor(&policy, &plan, Some(&map)).is_err());
}

#[test]
fn entity_cursor_round_trips_through_the_signed_codec() {
    let codec = sift_query::CursorCodec::new([7_u8; 32]).unwrap();
    let policy = QueryPolicy::default().with_cursor_codec(codec);
    let mut plan = simple_plan();
    plan.paging.mode = PagingMode::Cursor(None);
    let row = Item {
        id: 42,
        name: "z".to_owned(),
    };
    let token = entity_cursor(&policy, &plan, Some(&row))
        .unwrap()
        .expect("cursor token");
    let codec = policy.cursor_codec().unwrap();
    let cursor = codec.decode::<Item>(&token, &plan.order).unwrap();
    // The plan orders by id only (default order collapses to stable id).
    let values = cursor.values();
    assert!(
        values
            .iter()
            .any(|value| matches!(value, CursorValue::Scalar(sift_query::ScalarValue::I64(42))))
    );
}

#[test]
fn map_cursor_reads_projected_fields_and_rejects_gaps() {
    let codec = sift_query::CursorCodec::new([9_u8; 32]).unwrap();
    let policy = QueryPolicy::default().with_cursor_codec(codec);
    let mut plan = simple_plan();
    plan.paging.mode = PagingMode::Cursor(None);

    let mut map = sift_query_sqlx_common::RowMap::new();
    map.insert("id".to_owned(), sift_query::RowValue::I64(11));
    let token = map_cursor(&policy, &plan, Some(&map)).unwrap();
    assert!(token.is_some());

    // A row that does not project the ordering field cannot encode a cursor.
    let empty = sift_query_sqlx_common::RowMap::new();
    assert!(map_cursor(&policy, &plan, Some(&empty)).is_err());

    // List values are not valid cursor keys.
    let mut bad = sift_query_sqlx_common::RowMap::new();
    bad.insert(
        "id".to_owned(),
        sift_query::RowValue::List(vec![sift_query::RowValue::I64(1)]),
    );
    assert!(map_cursor(&policy, &plan, Some(&bad)).is_err());
}

#[tokio::test]
async fn bound_scan_enforces_the_row_budget() {
    let active = Arc::new(Semaphore::new(1));
    let waiting = Arc::new(Semaphore::new(4));
    let rows: Vec<Result<u32, SearchError>> = (0..10).map(Ok).collect();
    let stream: sift_query_sqlx_common::SearchStream<u32> =
        Box::pin(futures_util::stream::iter(rows));
    let policy = ScanPolicy::default()
        .with_max_rows(3)
        .with_batch_size(2)
        .with_timeout(Duration::from_secs(5));
    let mut bounded = bound_scan(active, waiting, stream, policy);
    let mut values = Vec::new();
    let mut failure = None;
    while let Some(item) = bounded.next().await {
        match item {
            Ok(value) => values.push(value),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    assert_eq!(values, vec![0, 1, 2]);
    assert!(matches!(
        failure,
        Some(SearchError::ScanLimitExceeded { max_rows: 3 })
    ));
}

#[tokio::test]
async fn bound_scan_passes_through_rows_within_budget() {
    let active = Arc::new(Semaphore::new(1));
    let waiting = Arc::new(Semaphore::new(4));
    let rows: Vec<Result<u32, SearchError>> = (0..3).map(Ok).collect();
    let stream: sift_query_sqlx_common::SearchStream<u32> =
        Box::pin(futures_util::stream::iter(rows));
    let policy = ScanPolicy::default()
        .with_max_rows(3)
        .with_batch_size(256)
        .with_timeout(Duration::from_secs(5));
    let collected: Vec<_> = bound_scan(active, waiting, stream, policy).collect().await;
    assert_eq!(collected.len(), 3);
    assert!(collected.iter().all(std::result::Result::is_ok));
}

#[tokio::test]
async fn bound_scan_fails_closed_when_the_waiting_queue_is_full() {
    // No active permits and no waiting permits: the scan cannot even queue.
    let active = Arc::new(Semaphore::new(0));
    let waiting = Arc::new(Semaphore::new(0));
    let rows: Vec<Result<u32, SearchError>> = vec![Ok(1)];
    let stream: sift_query_sqlx_common::SearchStream<u32> =
        Box::pin(futures_util::stream::iter(rows));
    let policy = ScanPolicy::default()
        .with_max_rows(10)
        .with_batch_size(1)
        .with_timeout(Duration::from_secs(5));
    let mut bounded = bound_scan(active, waiting, stream, policy);
    match bounded.next().await {
        Some(Err(SearchError::ScanQueueFull)) => {}
        other => panic!("expected ScanQueueFull, got {other:?}"),
    }
}

#[tokio::test]
async fn bound_scan_times_out_waiting_for_a_permit() {
    let active = Arc::new(Semaphore::new(1));
    let waiting = Arc::new(Semaphore::new(4));
    // Hold the single active permit so the scan must queue.
    let held = active.clone().try_acquire_owned().unwrap();
    let rows: Vec<Result<u32, SearchError>> = vec![Ok(1)];
    let stream: sift_query_sqlx_common::SearchStream<u32> =
        Box::pin(futures_util::stream::iter(rows));
    let policy = ScanPolicy::default()
        .with_max_rows(10)
        .with_batch_size(1)
        .with_timeout(Duration::from_millis(20));
    let mut bounded = bound_scan(active, waiting, stream, policy);
    match bounded.next().await {
        Some(Err(SearchError::Timeout(TimeoutStage::Scan))) => {}
        other => panic!("expected scan timeout, got {other:?}"),
    }
    drop(held);
}

#[tokio::test]
async fn bound_scan_propagates_inner_stream_errors() {
    let active = Arc::new(Semaphore::new(1));
    let waiting = Arc::new(Semaphore::new(4));
    let rows: Vec<Result<u32, SearchError>> = vec![
        Ok(1),
        Err(SearchError::Decode {
            column: "id".to_owned(),
            reason: "bad".to_owned(),
        }),
    ];
    let stream: sift_query_sqlx_common::SearchStream<u32> =
        Box::pin(futures_util::stream::iter(rows));
    let policy = ScanPolicy::default()
        .with_max_rows(10)
        .with_batch_size(1)
        .with_timeout(Duration::from_secs(5));
    let collected: Vec<_> = bound_scan(active, waiting, stream, policy).collect().await;
    assert_eq!(collected.len(), 2);
    assert!(matches!(collected[0], Ok(1)));
    assert!(matches!(collected[1], Err(SearchError::Decode { .. })));
}

#[test]
fn scan_plan_preserves_user_ordering_when_present() {
    let plan = plan_with(|builder| builder.order_by(ItemFields::NAME, SortOrder::Desc));
    let plan = scan_plan(plan, ScanPolicy::default()).unwrap();
    assert_eq!(plan.order.first().unwrap().field, ItemFields::NAME.id());
}
