use std::time::Duration;

use sift_query_core::RowValue;
use sift_query_sqlx::{
    NdjsonExportDescriptor, NdjsonExportPolicy, NdjsonExporter, Page, PgSearchError, RowMap,
    TimeoutStage,
};

fn row(pairs: &[(&str, RowValue)]) -> RowMap {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

#[tokio::test]
async fn pg_ndjson_exporter_writes_pages_and_enforces_limits() {
    let page = Page {
        data: vec![
            row(&[("id", RowValue::I64(1)), ("name", RowValue::Text("a\"b".to_owned()))]),
            row(&[("id", RowValue::I64(2)), ("name", RowValue::Null)]),
        ],
        total_count: 2,
        summaries: Vec::new(),
        next_cursor: None,
    };

    let exporter = NdjsonExporter::new(NdjsonExportPolicy::default())
        .with_concurrency(2)
        .unwrap();
    let mut out = Vec::new();
    let written = exporter.write_page(&mut out, &page).await.unwrap();
    assert_eq!(written, 2);
    let text = String::from_utf8(out).unwrap();
    assert_eq!(
        text,
        "{\"id\":1,\"name\":\"a\\\"b\"}\n{\"id\":2,\"name\":null}\n"
    );

    // Enforces max_rows budget.
    let tight = NdjsonExporter::new(NdjsonExportPolicy {
        max_rows: 1,
        ..NdjsonExportPolicy::default()
    });
    let mut out = Vec::new();
    let err = tight.write_page(&mut out, &page).await.unwrap_err();
    assert!(matches!(err, PgSearchError::ScanLimitExceeded { max_rows: 1 }));

    // Rejects zero timeout and zero batch size.
    let zero_timeout = NdjsonExporter::new(NdjsonExportPolicy {
        timeout: Duration::ZERO,
        ..NdjsonExportPolicy::default()
    });
    let mut out = Vec::new();
    let err = zero_timeout.write_page(&mut out, &page).await.unwrap_err();
    assert!(matches!(err, PgSearchError::Timeout(TimeoutStage::Export)));

    let zero_batch = NdjsonExporter::new(NdjsonExportPolicy {
        batch_size: 0,
        ..NdjsonExportPolicy::default()
    });
    let mut out = Vec::new();
    let err = zero_batch.write_page(&mut out, &page).await.unwrap_err();
    assert!(matches!(err, PgSearchError::Render(_)));

    assert!(NdjsonExporter::new(NdjsonExportPolicy::default()).with_concurrency(0).is_err());
}

#[test]
fn pg_ndjson_descriptor_validates_filenames() {
    let ok = NdjsonExportDescriptor::new("events.ndjson").unwrap();
    assert_eq!(ok.content_type, "application/x-ndjson; charset=utf-8");
    assert!(NdjsonExportDescriptor::new("events.JSONL").is_ok());
    assert!(NdjsonExportDescriptor::new("events.csv").is_err());
    assert!(NdjsonExportDescriptor::new("../events.ndjson").is_err());
}

#[cfg(feature = "postgres-types")]
#[tokio::test]
async fn pg_ndjson_exporter_serializes_postgres_types() {
    use std::ops::Bound;

    let range = sift_query_core::Int8Range::new(Bound::Included(1), Bound::Included(5)).unwrap();
    let net: ipnet::IpNet = "192.168.1.0/24".parse().unwrap();
    let page = Page {
        data: vec![row(&[
            ("arr_i64", RowValue::ArrayI64(vec![Some(10), None])),
            ("arr_txt", RowValue::ArrayText(vec![Some("hi".to_owned())])),
            ("range", RowValue::Int8Range(range)),
            ("net", RowValue::Network(net)),
        ])],
        total_count: 1,
        summaries: Vec::new(),
        next_cursor: None,
    };
    let exporter = NdjsonExporter::new(NdjsonExportPolicy::default());
    let mut out = Vec::new();
    let written = exporter.write_page(&mut out, &page).await.unwrap();
    assert_eq!(written, 1);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "{\"arr_i64\":[10,null],\"arr_txt\":[\"hi\"],\"range\":\"[1,6)\",\"net\":\"192.168.1.0/24\"}\n"
    );
}
