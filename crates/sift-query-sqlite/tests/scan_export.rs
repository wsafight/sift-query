extern crate sift_query_core as sift_query;

use sift_query_core::{RawParams, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::{
    CsvColumn, CsvExportPolicy, CsvExporter, NdjsonExportPolicy, NdjsonExporter, ScanPolicy,
    SearchError, SqliteSiftQuery,
};

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "ledger", default_order = "id:asc", stable_order = "id:asc")]
struct Ledger {
    #[search_field(column = "id", sortable, operators = [Eq])]
    id: i64,
    #[search_field(column = "amount", operators = [Eq, Ge])]
    amount: i32,
    #[search_field(column = "note", operators = [Eq])]
    note: Option<String>,
}

async fn fixture() -> SqliteSiftQuery {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE ledger (id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ledger (id, amount, note) VALUES
            (1, 5, 'plain'), (2, 10, NULL), (3, 15, 'say \"hi\"'),
            (4, 20, 'line1\nline2'), (5, 25, '+plus'), (6, 30, 'tab\tsep')",
    )
    .execute(&pool)
    .await
    .unwrap();
    SqliteSiftQuery::new(pool)
}

#[tokio::test]
async fn scan_returns_all_rows_in_stable_order() {
    let search = fixture().await;
    let rows = search
        .scan::<Ledger>(
            &RawParams::parse("").unwrap(),
            &ServerScope::unrestricted(),
            ScanPolicy::default(),
        )
        .unwrap()
        .await
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );
}

#[tokio::test]
async fn scan_applies_filters_and_map_rows_carry_nulls() {
    let search = fixture().await;
    let rows = search
        .scan_map::<Ledger>(
            &RawParams::parse("amount=10&amount-op=ge").unwrap(),
            &ServerScope::unrestricted(),
            ScanPolicy::default(),
        )
        .unwrap()
        .await
        .unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["id"], sift_query_core::RowValue::I64(2));
    assert_eq!(rows[0]["note"], sift_query_core::RowValue::Null);
    assert_eq!(
        rows[1]["note"],
        sift_query_core::RowValue::Text("say \"hi\"".to_owned())
    );
}

#[tokio::test]
async fn scan_exactly_at_budget_succeeds() {
    let search = fixture().await;
    let rows = search
        .scan::<Ledger>(
            &RawParams::parse("").unwrap(),
            &ServerScope::unrestricted(),
            ScanPolicy {
                max_rows: 6,
                ..ScanPolicy::default()
            },
        )
        .unwrap()
        .await
        .unwrap();
    assert_eq!(rows.len(), 6);
}

#[tokio::test]
async fn csv_export_writes_header_quotes_and_formula_protection() {
    let search = fixture().await;
    let mut output = Vec::new();
    let rows = CsvExporter::new(CsvExportPolicy::default())
        .with_columns([
            CsvColumn::new("id", "ID"),
            CsvColumn::new("amount", "Amount"),
            CsvColumn::new("note", "Note"),
        ])
        .export::<Ledger, _>(
            &search,
            &RawParams::parse("").unwrap(),
            &ServerScope::unrestricted(),
            &mut output,
        )
        .await
        .unwrap();
    assert_eq!(rows, 6);
    let text = String::from_utf8(output).unwrap();
    let expected = concat!(
        "ID,Amount,Note\n",
        "1,5,plain\n",
        "2,10,\n",
        "3,15,\"say \"\"hi\"\"\"\n",
        "4,20,\"line1\nline2\"\n",
        "5,25,'+plus\n",
        "6,30,\"tab\tsep\"\n",
    );
    assert_eq!(text, expected);
}

#[tokio::test]
async fn csv_export_respects_filter_and_projection() {
    let search = fixture().await;
    let mut output = Vec::new();
    let rows = CsvExporter::new(CsvExportPolicy::default())
        .export::<Ledger, _>(
            &search,
            &RawParams::parse("amount=20&amount-op=ge&onlySelect=id,amount").unwrap(),
            &ServerScope::unrestricted(),
            &mut output,
        )
        .await
        .unwrap();
    assert_eq!(rows, 3);
    // With no configured columns the export projects the query selection.
    let text = String::from_utf8(output).unwrap();
    assert_eq!(text, "id,amount\n4,20\n5,25\n6,30\n");
}

#[tokio::test]
async fn csv_export_enforces_max_rows_budget() {
    let search = fixture().await;
    let mut output = Vec::new();
    let Err(error) = CsvExporter::new(CsvExportPolicy {
        max_rows: 3,
        ..CsvExportPolicy::default()
    })
    .export::<Ledger, _>(
        &search,
        &RawParams::parse("").unwrap(),
        &ServerScope::unrestricted(),
        &mut output,
    )
    .await
    else {
        panic!("export beyond the row budget must fail")
    };
    assert!(matches!(
        error,
        SearchError::ScanLimitExceeded { max_rows: 3 }
    ));
}

#[tokio::test]
async fn csv_export_rejects_explicit_paging_params() {
    let search = fixture().await;
    let mut output = Vec::new();
    let Err(error) = CsvExporter::new(CsvExportPolicy::default())
        .export::<Ledger, _>(
            &search,
            &RawParams::parse("size=2").unwrap(),
            &ServerScope::unrestricted(),
            &mut output,
        )
        .await
    else {
        panic!("export must reject explicit paging")
    };
    assert!(matches!(error, SearchError::Param(_)));
}

fn fail_formatter(_: &sift_query_core::RowValue) -> Result<String, String> {
    Err("boom".to_owned())
}

#[tokio::test]
async fn csv_formatter_errors_abort_export() {
    let search = fixture().await;
    let mut column = CsvColumn::new("note", "Note");
    column.formatter = Some(fail_formatter);
    let mut output = Vec::new();
    let Err(error) = CsvExporter::new(CsvExportPolicy::default())
        .with_columns([column])
        .export::<Ledger, _>(
            &search,
            &RawParams::parse("").unwrap(),
            &ServerScope::unrestricted(),
            &mut output,
        )
        .await
    else {
        panic!("formatter errors must abort the export")
    };
    assert!(matches!(error, SearchError::Decode { .. }));
}

#[tokio::test]
async fn ndjson_export_serializes_nulls_and_escapes_strings() {
    let search = fixture().await;
    let mut output = Vec::new();
    let rows = NdjsonExporter::new(NdjsonExportPolicy::default())
        .export::<Ledger, _>(
            &search,
            &RawParams::parse("amount=15&amount-op=ge").unwrap(),
            &ServerScope::unrestricted(),
            &mut output,
        )
        .await
        .unwrap();
    assert_eq!(rows, 4);
    let text = String::from_utf8(output).unwrap();
    let expected = concat!(
        "{\"id\":3,\"amount\":15,\"note\":\"say \\\"hi\\\"\"}\n",
        "{\"id\":4,\"amount\":20,\"note\":\"line1\\nline2\"}\n",
        "{\"id\":5,\"amount\":25,\"note\":\"+plus\"}\n",
        "{\"id\":6,\"amount\":30,\"note\":\"tab\\tsep\"}\n",
    );
    assert_eq!(text, expected);
}

#[tokio::test]
async fn ndjson_export_emits_null_for_null_columns() {
    let search = fixture().await;
    let mut output = Vec::new();
    NdjsonExporter::new(NdjsonExportPolicy::default())
        .export::<Ledger, _>(
            &search,
            &RawParams::parse("id=2").unwrap(),
            &ServerScope::unrestricted(),
            &mut output,
        )
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "{\"id\":2,\"amount\":10,\"note\":null}\n"
    );
}

#[tokio::test]
async fn ndjson_export_enforces_max_rows_budget() {
    let search = fixture().await;
    let mut output = Vec::new();
    let Err(error) = NdjsonExporter::new(NdjsonExportPolicy {
        max_rows: 2,
        ..NdjsonExportPolicy::default()
    })
    .export::<Ledger, _>(
        &search,
        &RawParams::parse("").unwrap(),
        &ServerScope::unrestricted(),
        &mut output,
    )
    .await
    else {
        panic!("export beyond the row budget must fail")
    };
    assert!(matches!(
        error,
        SearchError::ScanLimitExceeded { max_rows: 2 }
    ));
}

#[tokio::test]
async fn search_enriched_records_single_observation_and_shares_timeout() {
    use sift_query_core::QueryPolicy;
    use sift_query_sqlite::{
        EnrichContext, ExtensionError, QueryObservation, QueryObserver, SqliteExecutionPolicy,
        TimeoutStage, TypedPageEnricher,
    };
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct RecordingObserver(Arc<Mutex<Vec<&'static str>>>);
    impl QueryObserver for RecordingObserver {
        fn completed(&self, observation: &QueryObservation) {
            self.0.lock().unwrap().push(observation.operation);
        }
    }

    struct TagEnricher(Duration);
    impl TypedPageEnricher<Ledger> for TagEnricher {
        fn enrich(
            &self,
            mut rows: Vec<Ledger>,
            _context: EnrichContext,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<Ledger>, ExtensionError>> + Send>> {
            let delay = self.0;
            Box::pin(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                for row in &mut rows {
                    row.note = Some(format!("enriched:{}", row.id));
                }
                Ok(rows)
            })
        }
    }

    let ops = Arc::new(Mutex::new(Vec::new()));
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE ledger (id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO ledger (id, amount, note) VALUES (1, 10, 'ok')")
        .execute(&pool)
        .await
        .unwrap();

    let search = SqliteSiftQuery::new(pool.clone())
        .with_query_observer(RecordingObserver(Arc::clone(&ops)));
    let page = search
        .search_enriched::<Ledger, _>(
            &RawParams::parse("").unwrap(),
            &ServerScope::unrestricted(),
            &TagEnricher(Duration::ZERO),
        )
        .await
        .unwrap();
    assert_eq!(page.data.len(), 1);
    assert_eq!(page.data[0].note.as_deref(), Some("enriched:1"));
    assert_eq!(
        *ops.lock().unwrap(),
        vec!["search_enriched"],
        "search_enriched must emit a single observation"
    );

    let tight = SqliteSiftQuery::new(pool).with_policy(
        QueryPolicy::default(),
        SqliteExecutionPolicy {
            timeout: Duration::from_millis(40),
        },
    );
    let err = tight
        .search_enriched::<Ledger, _>(
            &RawParams::parse("").unwrap(),
            &ServerScope::unrestricted(),
            &TagEnricher(Duration::from_millis(120)),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, SearchError::Timeout(TimeoutStage::Enrichment)));
}

#[tokio::test]
async fn custom_operator_executes_repeated_and_reordered_placeholders_in_sqlite() {
    use sift_query_core::{CustomOperator, QueryBuilder, QueryPolicy};

    let search = fixture().await;
    let policy = QueryPolicy::default();

    let repeated = CustomOperator::new("eq_or_eq", "({field} = {0} OR {field} = {0})", 1).unwrap();
    let query = QueryBuilder::<Ledger>::new(&policy)
        .custom(LedgerFields::AMOUNT, repeated, [15_i32])
        .build()
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(page.data.len(), 1);
    assert_eq!(page.data[0].id, 3);

    let reversed = CustomOperator::new(
        "rev_range",
        "({field} >= {1} AND {field} <= {0})",
        2,
    )
    .unwrap();
    let query = QueryBuilder::<Ledger>::new(&policy)
        .custom(LedgerFields::AMOUNT, reversed, [25_i32, 15_i32])
        .build()
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(
        page.data.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![3, 4, 5]
    );
}
