extern crate sift_query_core as sift_query;

use sift_query::RowValue;
use sift_query_sqlx_common::{
    ExportLimiter, NdjsonExportDescriptor, NdjsonExportPolicy, Page, RowMap, SearchError,
    write_ndjson_batch, write_ndjson_page,
};
use std::time::Duration;

fn row(pairs: &[(&str, RowValue)]) -> RowMap {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn text(value: &str) -> RowValue {
    RowValue::Text(value.to_owned())
}

#[test]
fn ndjson_descriptor_validates_filenames() {
    assert!(NdjsonExportDescriptor::new("").is_err());
    assert!(
        NdjsonExportDescriptor::new("events").is_err(),
        "missing extension"
    );
    assert!(
        NdjsonExportDescriptor::new("events.csv").is_err(),
        "wrong extension"
    );
    assert!(
        NdjsonExportDescriptor::new("events.NDJSON").is_ok(),
        "case-insensitive"
    );
    assert!(NdjsonExportDescriptor::new("events.JSONL").is_ok());
    assert!(NdjsonExportDescriptor::new("a/b.ndjson").is_err());
    assert!(NdjsonExportDescriptor::new("a\\b.ndjson").is_err());
    assert!(NdjsonExportDescriptor::new("a\"b.ndjson").is_err());
    assert!(NdjsonExportDescriptor::new("a\u{7f}b.ndjson").is_err());
    assert!(NdjsonExportDescriptor::new("a\rb.ndjson").is_err());
    // 128-byte boundary: 124 + ".ndjson" (7) = 131 would overflow, so use .jsonl (6).
    let exact = format!("{}.jsonl", "x".repeat(122));
    assert_eq!(exact.len(), 128);
    assert!(NdjsonExportDescriptor::new(&exact).is_ok());
    let over = format!("{}.jsonl", "x".repeat(123));
    assert!(NdjsonExportDescriptor::new(over).is_err());
    let ok = NdjsonExportDescriptor::new("events.ndjson").unwrap();
    assert_eq!(
        ok.content_disposition,
        "attachment; filename=\"events.ndjson\""
    );
}

#[tokio::test]
async fn empty_batch_writes_nothing() {
    let mut out = Vec::new();
    let count = write_ndjson_batch(&mut out, &[]).await.unwrap();
    assert_eq!(count, 0);
    assert_eq!(out, [] as [u8; 0]);
}

#[tokio::test]
async fn scalar_types_encode_as_json_values() {
    let rows = vec![row(&[
        ("null_field", RowValue::Null),
        ("flag", RowValue::Bool(true)),
        ("small", RowValue::I32(-3)),
        ("big", RowValue::I64(4_000_000_000)),
        ("ratio", RowValue::F64(1.5)),
    ])];
    let mut out = Vec::new();
    let count = write_ndjson_batch(&mut out, &rows).await.unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "{\"null_field\":null,\"flag\":true,\"small\":-3,\"big\":4000000000,\"ratio\":1.5}\n"
    );
}

#[tokio::test]
async fn non_finite_floats_encode_as_null() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let rows = vec![row(&[("v", RowValue::F64(value))])];
        let mut out = Vec::new();
        write_ndjson_batch(&mut out, &rows).await.unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "{\"v\":null}\n");
    }
    for value in [f32::NAN, f32::INFINITY] {
        let rows = vec![row(&[("v", RowValue::F32(value))])];
        let mut out = Vec::new();
        write_ndjson_batch(&mut out, &rows).await.unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "{\"v\":null}\n");
    }
}

#[tokio::test]
async fn bytes_encode_as_lowercase_hex() {
    let rows = vec![row(&[("blob", RowValue::Bytes(vec![0x00, 0xff, 0x10]))])];
    let mut out = Vec::new();
    write_ndjson_batch(&mut out, &rows).await.unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "{\"blob\":\"00ff10\"}\n");
}

#[tokio::test]
async fn strings_escape_json_control_characters() {
    let nasty = "a\"b\\c\u{08}\u{0c}\n\r\t\u{01}d";
    let rows = vec![row(&[("s", text(nasty))])];
    let mut out = Vec::new();
    write_ndjson_batch(&mut out, &rows).await.unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "{\"s\":\"a\\\"b\\\\c\\b\\f\\n\\r\\t\\u0001d\"}\n"
    );
}

#[tokio::test]
async fn keys_are_escaped_too() {
    let mut row = RowMap::new();
    row.insert("ke\"y".to_owned(), RowValue::I64(1));
    let mut out = Vec::new();
    write_ndjson_batch(&mut out, &[row]).await.unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "{\"ke\\\"y\":1}\n");
}

#[tokio::test]
async fn write_ndjson_page_enforces_max_rows() {
    let policy = NdjsonExportPolicy::default()
        .with_max_rows(1)
        .with_timeout(Duration::from_secs(5))
        .with_batch_size(10);
    let page = Page {
        data: vec![
            row(&[("id", RowValue::I64(1))]),
            row(&[("id", RowValue::I64(2))]),
        ],
        total_count: 2,
        summaries: Vec::new(),
        next_cursor: None,
    };
    let mut out = Vec::new();
    let result = write_ndjson_page(policy, None, &mut out, &page).await;
    assert!(matches!(
        result,
        Err(SearchError::ScanLimitExceeded { max_rows: 1 })
    ));
    assert_eq!(out, [] as [u8; 0]);
}

#[tokio::test]
async fn write_ndjson_page_streams_a_valid_page() {
    let policy = NdjsonExportPolicy::default()
        .with_max_rows(10)
        .with_timeout(Duration::from_secs(5))
        .with_batch_size(10);
    let page = Page {
        data: vec![row(&[("id", RowValue::I64(1))])],
        total_count: 1,
        summaries: Vec::new(),
        next_cursor: None,
    };
    let mut out = Vec::new();
    let count = write_ndjson_page(policy, None, &mut out, &page)
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(String::from_utf8(out).unwrap(), "{\"id\":1}\n");
}

#[tokio::test]
async fn write_ndjson_page_validates_the_policy_first() {
    let bad = NdjsonExportPolicy::default()
        .with_max_rows(0)
        .with_timeout(Duration::from_secs(5))
        .with_batch_size(10);
    let page = Page {
        data: vec![],
        total_count: 0,
        summaries: Vec::new(),
        next_cursor: None,
    };
    let mut out = Vec::new();
    assert!(matches!(
        write_ndjson_page(bad, None, &mut out, &page).await,
        Err(SearchError::ScanLimitExceeded { max_rows: 0 })
    ));
}

#[tokio::test]
async fn write_ndjson_page_honours_the_export_limiter() {
    let policy = NdjsonExportPolicy::default()
        .with_max_rows(10)
        .with_timeout(Duration::from_millis(30))
        .with_batch_size(10);
    let limiter = ExportLimiter::new(1).unwrap();
    let permit = limiter.acquire().await.unwrap();
    let page = Page {
        data: vec![row(&[("id", RowValue::I64(1))])],
        total_count: 1,
        summaries: Vec::new(),
        next_cursor: None,
    };
    let mut out = Vec::new();
    let result = write_ndjson_page(policy, Some(&limiter), &mut out, &page).await;
    assert!(matches!(result, Err(SearchError::Timeout(_))));
    drop(permit);
}

#[tokio::test]
async fn write_ndjson_batch_serializes_lists() {
    let rows = vec![row(&[(
        "tags",
        RowValue::List(vec![
            RowValue::Text("a\"b".to_owned()),
            RowValue::I64(7),
            RowValue::Null,
        ]),
    )])];
    let mut out = Vec::new();
    write_ndjson_batch(&mut out, &rows).await.unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "{\"tags\":[\"a\\\"b\",7,null]}\n"
    );
}

#[cfg(feature = "postgres-types")]
#[tokio::test]
async fn write_ndjson_batch_serializes_postgres_types() {
    use std::ops::Bound;

    let range = sift_query::Int8Range::new(Bound::Included(10), Bound::Excluded(20)).unwrap();
    let rows = vec![row(&[
        ("nums", RowValue::ArrayI64(vec![Some(1), None, Some(3)])),
        (
            "labels",
            RowValue::ArrayText(vec![Some("a\"b".to_owned()), None]),
        ),
        ("span", RowValue::Int8Range(range)),
    ])];
    let mut out = Vec::new();
    write_ndjson_batch(&mut out, &rows).await.unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "{\"nums\":[1,null,3],\"labels\":[\"a\\\"b\",null],\"span\":\"[10,20)\"}\n"
    );
}
