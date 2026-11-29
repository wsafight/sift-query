extern crate sift_query_core as sift_query;

use sift_query::{ParamError, QueryBuilder, QueryPlan, QueryPolicy, QueryTarget, RowValue, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlx_common::{
    CsvColumn, CsvExportPolicy, Extensions, Observers, Page, RowMap, SearchError,
    export_csv_stream, resolve_export_columns, write_csv_page,
};
use std::time::Duration;

#[derive(Debug, SearchEntity)]
#[search_entity(stable_order = "id:asc", default_order = "id:asc")]
struct Order {
    #[search_field(sortable, operators = [Eq])]
    id: i64,
    #[search_field(sortable, operators = [Eq])]
    total: i64,
}

fn row(pairs: &[(&str, RowValue)]) -> RowMap {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn map_plan(build: impl FnOnce(QueryBuilder<'_, Order>) -> QueryBuilder<'_, Order>) -> QueryPlan<Order> {
    let policy = QueryPolicy::default();
    let query = build(QueryBuilder::<Order>::new(&policy)).build().unwrap();
    QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::MapPage).unwrap()
}

fn policy() -> CsvExportPolicy {
    CsvExportPolicy {
        max_rows: 100,
        timeout: Duration::from_secs(5),
        batch_size: 10,
    }
}

#[test]
fn resolve_export_columns_defaults_to_the_plan_projection() {
    let plan = map_plan(|builder| builder);
    let columns = resolve_export_columns(&plan, &[]).unwrap();
    let fields: Vec<&str> = columns.iter().map(|column| column.field.as_str()).collect();
    assert_eq!(fields, ["id", "total"]);
}

#[test]
fn resolve_export_columns_accepts_explicit_valid_columns() {
    let plan = map_plan(|builder| builder);
    let columns = resolve_export_columns(&plan, &[CsvColumn::new("total", "Total")]).unwrap();
    assert_eq!(columns.len(), 1);
    assert_eq!(columns[0].title, "Total");
}

#[test]
fn resolve_export_columns_rejects_unknown_unprojected_and_duplicate_columns() {
    let plan = map_plan(|builder| builder);

    match resolve_export_columns(&plan, &[CsvColumn::new("ghost", "Ghost")]) {
        Err(SearchError::Param(ParamError::UnknownField(field))) => assert_eq!(field, "ghost"),
        other => panic!("expected unknown field, got {other:?}"),
    }

    // Restrict the projection to `id` only; `total` is no longer exportable.
    let narrow = map_plan(|builder| builder.only_select(OrderFields::ID));
    match resolve_export_columns(&narrow, &[CsvColumn::new("total", "Total")]) {
        Err(SearchError::Param(ParamError::NotSelectable(field))) => assert_eq!(field, "total"),
        other => panic!("expected not selectable, got {other:?}"),
    }

    let duplicates = [CsvColumn::new("id", "One"), CsvColumn::new("id", "Two")];
    assert!(matches!(
        resolve_export_columns(&plan, &duplicates),
        Err(SearchError::Param(ParamError::NotSelectable(_)))
    ));
}

#[test]
fn resolve_export_columns_validates_label_sources_against_entity_fields() {
    let plan = map_plan(|builder| builder);
    let resolved = resolve_export_columns(&plan, &[CsvColumn::label("id", "ID label")]).unwrap();
    assert_eq!(resolved[0].field, "idLabel");
    assert!(matches!(
        resolve_export_columns(&plan, &[CsvColumn::label("ghost", "Ghost")]),
        Err(SearchError::Param(ParamError::UnknownField(_)))
    ));
}

#[tokio::test]
async fn write_csv_page_enforces_row_and_policy_budgets() {
    let page = Page {
        data: vec![
            row(&[("id", RowValue::I64(1))]),
            row(&[("id", RowValue::I64(2))]),
        ],
        total_count: 2,
        summaries: Vec::new(),
        next_cursor: None,
    };
    let columns = [CsvColumn::new("id", "id")];
    let tight = CsvExportPolicy {
        max_rows: 1,
        ..policy()
    };
    let mut out = Vec::new();
    let result = write_csv_page(tight, &columns, None, &mut out, &page).await;
    assert!(matches!(
        result,
        Err(SearchError::ScanLimitExceeded { max_rows: 1 })
    ));
    assert!(out.is_empty(), "nothing is written before the budget check");

    let degenerate = CsvExportPolicy {
        max_rows: 0,
        ..policy()
    };
    let mut out = Vec::new();
    assert!(write_csv_page(degenerate, &columns, None, &mut out, &page).await.is_err());
}

#[tokio::test]
async fn write_csv_page_writes_header_and_rows() {
    let page = Page {
        data: vec![row(&[("id", RowValue::I64(3))])],
        total_count: 1,
        summaries: Vec::new(),
        next_cursor: None,
    };
    let columns = [CsvColumn::new("id", "Order ID")];
    let mut out = Vec::new();
    let count = write_csv_page(policy(), &columns, None, &mut out, &page).await.unwrap();
    assert_eq!(count, 1);
    assert_eq!(String::from_utf8(out).unwrap(), "Order ID\n3\n");
}

#[tokio::test]
async fn export_csv_stream_batches_and_counts_rows() {
    let columns = [CsvColumn::new("id", "id")];
    let observers = Observers::default();
    let extensions = Extensions::default();
    let rows: Vec<Result<RowMap, SearchError>> = (0..5)
        .map(|id| Ok(row(&[("id", RowValue::I64(id))])))
        .collect();
    let stream: sift_query_sqlx_common::SearchStream<RowMap> =
        Box::pin(futures_util::stream::iter(rows));
    let mut out = Vec::new();
    let count = export_csv_stream::<Order, _>(
        CsvExportPolicy {
            batch_size: 2,
            ..policy()
        },
        &columns,
        &observers,
        &extensions,
        stream,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(count, 5);
    assert_eq!(String::from_utf8(out).unwrap(), "id\n0\n1\n2\n3\n4\n");
}

#[tokio::test]
async fn export_csv_stream_propagates_row_errors() {
    let columns = [CsvColumn::new("id", "id")];
    let observers = Observers::default();
    let extensions = Extensions::default();
    let rows: Vec<Result<RowMap, SearchError>> = vec![
        Ok(row(&[("id", RowValue::I64(1))])),
        Err(SearchError::ScanQueueFull),
    ];
    let stream: sift_query_sqlx_common::SearchStream<RowMap> =
        Box::pin(futures_util::stream::iter(rows));
    let mut out = Vec::new();
    let result = export_csv_stream::<Order, _>(
        policy(),
        &columns,
        &observers,
        &extensions,
        stream,
        &mut out,
    )
    .await;
    assert!(matches!(result, Err(SearchError::ScanQueueFull)));
}

#[tokio::test]
async fn export_csv_stream_times_out_on_stalled_input() {
    let columns = [CsvColumn::new("id", "id")];
    let observers = Observers::default();
    let extensions = Extensions::default();
    let stream: sift_query_sqlx_common::SearchStream<RowMap> = Box::pin(
        futures_util::stream::pending::<Result<RowMap, SearchError>>(),
    );
    let mut out = Vec::new();
    let result = export_csv_stream::<Order, _>(
        CsvExportPolicy {
            timeout: Duration::from_millis(20),
            ..policy()
        },
        &columns,
        &observers,
        &extensions,
        stream,
        &mut out,
    )
    .await;
    assert!(matches!(result, Err(SearchError::Timeout(_))));
    // The header is written before rows are consumed; only row output is missing.
    drop(out);
}

#[tokio::test]
async fn export_csv_stream_uses_stream_batching_across_batches() {
    let columns = [CsvColumn::new("id", "id")];
    let observers = Observers::default();
    let extensions = Extensions::default();
    // 5 rows with batch size 2 exercises the batch boundary twice plus a remainder.
    let rows: Vec<Result<RowMap, SearchError>> = (0..5)
        .map(|id| Ok(row(&[("id", RowValue::I64(id))])))
        .collect();
    let stream: sift_query_sqlx_common::SearchStream<RowMap> =
        Box::pin(futures_util::stream::iter(rows));
    let mut out = Vec::new();
    export_csv_stream::<Order, _>(
        CsvExportPolicy {
            batch_size: 2,
            ..policy()
        },
        &columns,
        &observers,
        &extensions,
        stream,
        &mut out,
    )
    .await
    .unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.lines().count(), 6, "header plus five rows");
}
