extern crate sift_query_core as sift_query;

use sift_query::RowValue;
use sift_query_sqlx_common::{
    CsvColumn, CsvExportDescriptor, ExportLimiter, RowMap, SearchError, column_values,
    validate_export_policy, write_record, write_row_batch, write_rows,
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

async fn write_one_line(cell: &str) -> String {
    let mut out = Vec::new();
    write_record(&mut out, [cell]).await.unwrap();
    String::from_utf8(out).unwrap()
}

#[tokio::test]
async fn formula_injection_is_neutralized_with_a_leading_apostrophe() {
    for cell in ["=1+1", "+SUM(A1)", "-2", "@cmd", "  =SPACE()"] {
        let line = write_one_line(cell).await;
        assert!(
            line.starts_with('\''),
            "cell {cell:?} must be apostrophe-protected, got {line:?}"
        );
    }
}

#[tokio::test]
async fn control_character_prefix_is_treated_as_a_formula_trigger() {
    // Cells starting with tab, CR or LF are both quoted and apostrophe-protected.
    for cell in ["\t=SUM(1)", "\n=SUM(1)", "\rcmd"] {
        let line = write_one_line(cell).await;
        assert!(line.starts_with("\"'"), "cell {cell:?} got {line:?}");
        assert!(line.ends_with("\"\n"), "cell {cell:?} got {line:?}");
    }
}

#[tokio::test]
async fn leading_whitespace_before_a_formula_is_still_protected() {
    let line = write_one_line(" \t =cmd").await;
    assert!(line.starts_with("\"'"), "got {line:?}");
    assert!(line.ends_with("\"\n"), "got {line:?}");
}

#[tokio::test]
async fn quoting_covers_commas_quotes_and_newlines() {
    assert_eq!(write_one_line("a,b").await, "\"a,b\"\n");
    assert_eq!(write_one_line("say \"hi\"").await, "\"say \"\"hi\"\"\"\n");
    assert_eq!(write_one_line("line1\nline2").await, "\"line1\nline2\"\n");
    assert_eq!(write_one_line("plain").await, "plain\n");
    assert_eq!(write_one_line("").await, "\n");
}

#[tokio::test]
async fn records_join_cells_with_commas() {
    let mut out = Vec::new();
    write_record(&mut out, ["a", "b,c", "d"]).await.unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "a,\"b,c\",d\n");
}

#[test]
fn csv_descriptor_rejects_unsafe_or_invalid_filenames() {
    assert!(CsvExportDescriptor::new("").is_err());
    assert!(
        CsvExportDescriptor::new("orders").is_err(),
        "missing .csv suffix"
    );
    assert!(CsvExportDescriptor::new("orders.txt").is_err());
    assert!(
        CsvExportDescriptor::new("orders.CSV").is_ok(),
        "case-insensitive suffix"
    );
    assert!(
        CsvExportDescriptor::new("a/b.csv").is_err(),
        "path separator"
    );
    assert!(CsvExportDescriptor::new("a\\b.csv").is_err(), "backslash");
    assert!(CsvExportDescriptor::new("a\rb.csv").is_err());
    assert!(CsvExportDescriptor::new("a\nb.csv").is_err());
    assert!(CsvExportDescriptor::new("a\"b.csv").is_err());
    assert!(
        CsvExportDescriptor::new("a\u{7f}b.csv").is_err(),
        "DEL control char"
    );
    assert!(
        CsvExportDescriptor::new("a\u{1f}b.csv").is_err(),
        "C0 control char"
    );
    // Exactly 128 bytes is accepted, 129 is not.
    let exact = format!("{}.csv", "x".repeat(124));
    assert_eq!(exact.len(), 128);
    assert!(CsvExportDescriptor::new(&exact).is_ok());
    let over = format!("{}.csv", "x".repeat(125));
    assert!(CsvExportDescriptor::new(over).is_err());
    let ok = CsvExportDescriptor::new("report.csv").unwrap();
    assert_eq!(
        ok.content_disposition,
        "attachment; filename=\"report.csv\""
    );
    assert_eq!(ok.filename, "report.csv");
}

#[test]
fn export_policy_rejects_degenerate_budgets() {
    assert!(matches!(
        validate_export_policy(0, Duration::from_secs(1), 1),
        Err(SearchError::ScanLimitExceeded { max_rows: 0 })
    ));
    assert!(matches!(
        validate_export_policy(1, Duration::ZERO, 1),
        Err(SearchError::Timeout(_))
    ));
    assert!(matches!(
        validate_export_policy(1, Duration::from_secs(1), 0),
        Err(SearchError::Decode { .. })
    ));
    assert!(validate_export_policy(1, Duration::from_secs(1), 16_384).is_ok());
    assert!(matches!(
        validate_export_policy(1, Duration::from_secs(1), 16_385),
        Err(SearchError::Decode { .. })
    ));
    assert!(validate_export_policy(1, Duration::from_nanos(1), 1).is_ok());
}

#[test]
fn export_limiter_bounds_concurrency_configuration() {
    assert!(ExportLimiter::new(0).is_err());
    assert!(ExportLimiter::new(1024).is_ok());
    assert!(ExportLimiter::new(1025).is_err());
    // The default limiter is a single-permit gate.
    let _default = ExportLimiter::default();
}

#[tokio::test]
async fn export_limiter_blocks_beyond_its_permit_count() {
    let limiter = ExportLimiter::new(1).unwrap();
    let permit = limiter.acquire().await.unwrap();
    // The only permit is held, so an acquire with a short timeout must expire.
    let blocked = limiter
        .acquire_with_timeout(Duration::from_millis(20))
        .await;
    assert!(matches!(blocked, Err(SearchError::Timeout(_))));
    drop(permit);
    assert!(limiter.acquire().await.is_ok());
}

#[tokio::test]
async fn write_rows_infers_columns_from_the_first_row() {
    let rows = vec![row(&[("id", RowValue::I64(1)), ("name", text("x"))])];
    let mut out = Vec::new();
    let count = write_rows(&mut out, &rows, &[]).await.unwrap();
    assert_eq!(count, 1);
    assert_eq!(String::from_utf8(out).unwrap(), "id,name\n1,x\n");
}

#[tokio::test]
async fn write_rows_with_empty_columns_and_empty_rows_is_a_noop() {
    let mut out = Vec::new();
    let count = write_rows(&mut out, &[], &[]).await.unwrap();
    assert_eq!(count, 0);
    assert_eq!(out, [] as [u8; 0]);
}

#[tokio::test]
async fn write_rows_emits_empty_cells_for_missing_fields() {
    let columns = [
        CsvColumn::new("id", "ID"),
        CsvColumn::new("absent", "Absent"),
    ];
    let rows = vec![row(&[("id", RowValue::I64(7))])];
    let mut out = Vec::new();
    write_rows(&mut out, &rows, &columns).await.unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "ID,Absent\n7,\n");
}

#[tokio::test]
async fn write_rows_encodes_nulls_and_scalars_as_external_text() {
    let columns = [
        CsvColumn::new("n", "n"),
        CsvColumn::new("b", "b"),
        CsvColumn::new("f", "f"),
    ];
    let rows = vec![row(&[
        ("n", RowValue::Null),
        ("b", RowValue::Bool(true)),
        ("f", RowValue::F64(2.5)),
    ])];
    let mut out = Vec::new();
    write_rows(&mut out, &rows, &columns).await.unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "n,b,f\n,true,2.5\n");
}

#[test]
fn column_values_applies_formatters_and_maps_errors_to_decode() {
    #[allow(clippy::unnecessary_wraps)]
    fn upper(value: &RowValue) -> Result<String, String> {
        Ok(value.to_external_text().to_uppercase())
    }
    fn fail(_: &RowValue) -> Result<String, String> {
        Err("boom".to_owned())
    }
    let row = row(&[("name", text("alice"))]);
    let columns = [CsvColumn {
        field: "name".to_owned(),
        title: "Name".to_owned(),
        label_source: None,
        formatter: Some(upper),
    }];
    assert_eq!(column_values(&row, &columns).unwrap(), vec!["ALICE"]);
    let failing = [CsvColumn {
        field: "name".to_owned(),
        title: "Name".to_owned(),
        label_source: None,
        formatter: Some(fail),
    }];
    match column_values(&row, &failing) {
        Err(SearchError::Decode { column, reason }) => {
            assert_eq!(column, "name");
            assert_eq!(reason, "boom");
        }
        other => panic!("expected decode error, got {other:?}"),
    }
    // Missing fields still format as the Null placeholder.
    let missing = [CsvColumn::new("gone", "gone")];
    assert_eq!(column_values(&row, &missing).unwrap(), vec![""]);
}

#[test]
fn csv_column_label_derives_the_target_field_name() {
    let column = CsvColumn::label("status", "Status");
    assert_eq!(column.field, "statusLabel");
    assert_eq!(column.label_source.as_deref(), Some("status"));
    assert_eq!(column.title, "Status");
}

#[tokio::test]
async fn write_row_batch_preserves_completed_rows_when_a_later_row_fails() {
    fn fail_negative(value: &RowValue) -> Result<String, String> {
        match value {
            RowValue::I64(v) if *v < 0 => Err("negative".to_owned()),
            other => Ok(other.to_external_text()),
        }
    }
    let columns = [CsvColumn {
        field: "id".to_owned(),
        title: "id".to_owned(),
        label_source: None,
        formatter: Some(fail_negative),
    }];
    let rows = vec![
        row(&[("id", RowValue::I64(1))]),
        row(&[("id", RowValue::I64(-2))]),
        row(&[("id", RowValue::I64(3))]),
    ];
    let mut out = Vec::new();
    let result = write_row_batch(&mut out, &rows, &columns).await;
    assert!(matches!(result, Err(SearchError::Decode { .. })));
    // The first row was fully written before the failure; no partial row leaks.
    assert_eq!(String::from_utf8(out).unwrap(), "1\n");
}

#[tokio::test]
async fn write_row_batch_counts_all_rows_on_success() {
    let columns = [CsvColumn::new("id", "id")];
    let rows: Vec<RowMap> = (0..5).map(|id| row(&[("id", RowValue::I64(id))])).collect();
    let mut out = Vec::new();
    let count = write_row_batch(&mut out, &rows, &columns).await.unwrap();
    assert_eq!(count, 5);
    assert_eq!(String::from_utf8(out).unwrap(), "0\n1\n2\n3\n4\n");
}
