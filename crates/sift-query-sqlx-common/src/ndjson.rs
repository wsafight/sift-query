//! Bounded, zero-dependency streaming NDJSON (JSON Lines) export.

use std::fmt::Write as _;
use std::time::Duration;

use futures_util::StreamExt;
use sift_query_core::{RowValue, SearchEntity};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout_at};

use crate::{
    ExportLimiter, Extensions, Observers, Page, RowMap, SearchError, SearchStream, TimeoutStage,
    validate_export_policy,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct NdjsonExportPolicy {
    pub max_rows: u32,
    pub timeout: Duration,
    pub batch_size: u32,
}

impl Default for NdjsonExportPolicy {
    fn default() -> Self {
        Self {
            max_rows: 100_000,
            timeout: Duration::from_secs(60),
            batch_size: 1000,
        }
    }
}

impl NdjsonExportPolicy {
    /// Builder-style setters keep the struct `#[non_exhaustive]` constructible:
    /// chain them on `Self::default()` instead of using struct literal syntax,
    /// which is unavailable outside the defining crate.
    #[must_use]
    pub fn with_max_rows(self, max_rows: u32) -> Self {
        Self { max_rows, ..self }
    }

    #[must_use]
    pub fn with_timeout(self, timeout: Duration) -> Self {
        Self { timeout, ..self }
    }

    #[must_use]
    pub fn with_batch_size(self, batch_size: u32) -> Self {
        Self { batch_size, ..self }
    }
}

/// HTTP metadata for a generated NDJSON response. The filename is validated so
/// it cannot inject response headers or path separators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NdjsonExportDescriptor {
    pub filename: String,
    pub content_type: &'static str,
    pub content_disposition: String,
}

impl NdjsonExportDescriptor {
    pub fn new(filename: impl Into<String>) -> Result<Self, String> {
        let filename = filename.into();
        let has_valid_ext = std::path::Path::new(&filename)
            .extension()
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("ndjson") || ext.eq_ignore_ascii_case("jsonl")
            });
        if filename.is_empty()
            || filename.len() > 128
            || filename.contains(['/', '\\', '\r', '\n', '"'])
            || filename.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
            || !has_valid_ext
        {
            return Err("NDJSON filename must be a safe .ndjson or .jsonl basename".to_owned());
        }
        Ok(Self {
            content_disposition: format!("attachment; filename=\"{filename}\""),
            filename,
            content_type: "application/x-ndjson; charset=utf-8",
        })
    }
}

/// Writes a batch of rows as newline-delimited JSON objects using bounded
/// output chunks so wide rows do not accumulate unbounded in-memory buffers.
pub async fn write_ndjson_batch<W>(writer: &mut W, rows: &[RowMap]) -> Result<u32, SearchError>
where
    W: AsyncWrite + Unpin,
{
    const MAX_BUFFER_BYTES: usize = 64 * 1024;
    if rows.is_empty() {
        return Ok(0);
    }
    let mut buffer = String::with_capacity(rows.len().saturating_mul(64).min(MAX_BUFFER_BYTES));
    for row in rows {
        write_row_json(&mut buffer, row);
        buffer.push('\n');
        if buffer.len() >= MAX_BUFFER_BYTES {
            writer
                .write_all(buffer.as_bytes())
                .await
                .map_err(SearchError::ExportIo)?;
            buffer.clear();
        }
    }
    if !buffer.is_empty() {
        writer
            .write_all(buffer.as_bytes())
            .await
            .map_err(SearchError::ExportIo)?;
    }
    u32::try_from(rows.len()).map_err(|_| SearchError::ScanLimitExceeded { max_rows: u32::MAX })
}

/// Writes a single pre-fetched `Page<RowMap>` as NDJSON with policy and concurrency enforcement.
pub async fn write_ndjson_page<W>(
    policy: NdjsonExportPolicy,
    limiter: Option<&ExportLimiter>,
    writer: &mut W,
    page: &Page<RowMap>,
) -> Result<u32, SearchError>
where
    W: AsyncWrite + Unpin,
{
    validate_export_policy(policy.max_rows, policy.timeout, policy.batch_size)?;
    let deadline = Instant::now()
        .checked_add(policy.timeout)
        .unwrap_or_else(Instant::now);
    let _permit = match limiter {
        Some(limiter) => Some(limiter.acquire_until(deadline).await?),
        None => None,
    };
    if page.data.len() > policy.max_rows as usize {
        return Err(SearchError::ScanLimitExceeded {
            max_rows: policy.max_rows,
        });
    }
    timeout_at(deadline, async {
        let count = write_ndjson_batch(writer, &page.data).await?;
        writer.flush().await.map_err(SearchError::ExportIo)?;
        Ok(count)
    })
    .await
    .map_err(|_| SearchError::Timeout(TimeoutStage::Export))?
}

/// Streams a `SearchStream<RowMap>` into an NDJSON writer bounded by an explicit deadline.
#[allow(clippy::too_many_arguments)]
pub async fn export_ndjson_stream_until<E, W>(
    policy: NdjsonExportPolicy,
    observers: &Observers,
    extensions: &Extensions,
    mut rows: SearchStream<RowMap>,
    writer: &mut W,
    deadline: Instant,
) -> Result<u32, SearchError>
where
    E: SearchEntity,
    W: AsyncWrite + Unpin,
{
    let export = async {
        timeout_at(deadline, async {
            let mut count = 0_u32;
            let mut batch = Vec::with_capacity(policy.batch_size as usize);
            while let Some(row) = rows.next().await {
                batch.push(row?);
                if batch.len() == policy.batch_size as usize {
                    count += write_enriched_batch::<E, W>(
                        extensions,
                        writer,
                        std::mem::replace(
                            &mut batch,
                            Vec::with_capacity(policy.batch_size as usize),
                        ),
                    )
                    .await?;
                }
            }
            if !batch.is_empty() {
                count += write_enriched_batch::<E, W>(extensions, writer, batch).await?;
            }
            writer.flush().await.map_err(SearchError::ExportIo)?;
            Ok(count)
        })
        .await
        .map_err(|_| SearchError::Timeout(TimeoutStage::Export))?
    };
    observers
        .observe(E::META.entity_name, "ndjson_export", export, |count| {
            *count as usize
        })
        .await
}

async fn write_enriched_batch<E, W>(
    extensions: &Extensions,
    writer: &mut W,
    rows: Vec<RowMap>,
) -> Result<u32, SearchError>
where
    E: SearchEntity,
    W: AsyncWrite + Unpin,
{
    let page = extensions
        .enrich_page(
            E::META.entity_name,
            "ndjson_export",
            Page {
                data: rows,
                total_count: 0,
                summaries: Vec::new(),
                next_cursor: None,
            },
        )
        .await
        .map_err(SearchError::Extension)?;
    write_ndjson_batch(writer, &page.data).await
}

fn write_row_json(out: &mut String, row: &RowMap) {
    out.push('{');
    for (index, (key, value)) in row.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_json_string(out, key);
        out.push(':');
        write_row_value_json(out, value);
    }
    out.push('}');
}

fn write_row_value_json(out: &mut String, value: &RowValue) {
    match value {
        RowValue::Null => out.push_str("null"),
        RowValue::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
        RowValue::I32(v) => {
            let _ = write!(out, "{v}");
        }
        RowValue::I64(v) => {
            let _ = write!(out, "{v}");
        }
        RowValue::F32(v) => {
            if v.is_finite() {
                let _ = write!(out, "{v}");
            } else {
                out.push_str("null");
            }
        }
        RowValue::F64(v) => {
            if v.is_finite() {
                let _ = write!(out, "{v}");
            } else {
                out.push_str("null");
            }
        }
        RowValue::Text(v) => write_json_string(out, v),
        RowValue::Bytes(bytes) => {
            out.push('"');
            for byte in bytes {
                let _ = write!(out, "{byte:02x}");
            }
            out.push('"');
        }
        #[cfg(feature = "decimal")]
        RowValue::Decimal(v) => write_json_string(out, &v.to_string()),
        #[cfg(feature = "chrono")]
        RowValue::Date(v) => write_json_string(out, &v.to_string()),
        #[cfg(feature = "chrono")]
        RowValue::Time(v) => write_json_string(out, &v.to_string()),
        #[cfg(feature = "chrono")]
        RowValue::DateTime(v) => {
            write_json_string(out, &v.format("%Y-%m-%dT%H:%M:%S%.f").to_string());
        }
        #[cfg(feature = "chrono")]
        RowValue::Timestamp(v) => write_json_string(out, &v.to_rfc3339()),
        #[cfg(feature = "uuid")]
        RowValue::Uuid(v) => write_json_string(out, &v.to_string()),
        #[cfg(feature = "json")]
        RowValue::Json(v) => out.push_str(&v.to_string()),
        RowValue::List(values) => {
            out.push('[');
            for (index, item) in values.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_row_value_json(out, item);
            }
            out.push(']');
        }
        #[cfg(feature = "postgres-types")]
        RowValue::ArrayI64(values) => {
            out.push('[');
            for (index, item) in values.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                match item {
                    Some(v) => {
                        let _ = write!(out, "{v}");
                    }
                    None => out.push_str("null"),
                }
            }
            out.push(']');
        }
        #[cfg(feature = "postgres-types")]
        RowValue::ArrayText(values) => {
            out.push('[');
            for (index, item) in values.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                match item {
                    Some(v) => write_json_string(out, v),
                    None => out.push_str("null"),
                }
            }
            out.push(']');
        }
        #[cfg(feature = "postgres-types")]
        RowValue::Int8Range(v) => write_json_string(out, &v.to_string()),
        #[cfg(feature = "postgres-types")]
        RowValue::Network(v) => write_json_string(out, &v.to_string()),
        _ => out.push_str("null"),
    }
}

fn write_json_string(out: &mut String, input: &str) {
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_validates_safe_ndjson_filenames() {
        let ok = NdjsonExportDescriptor::new("users.ndjson").unwrap();
        assert_eq!(ok.content_type, "application/x-ndjson; charset=utf-8");
        assert_eq!(
            ok.content_disposition,
            "attachment; filename=\"users.ndjson\""
        );
        assert!(NdjsonExportDescriptor::new("events.jsonl").is_ok());
        assert!(NdjsonExportDescriptor::new("../bad.ndjson").is_err());
        assert!(NdjsonExportDescriptor::new("users.csv").is_err());
    }

    #[tokio::test]
    async fn ndjson_escapes_strings_and_handles_nulls() {
        let mut row = RowMap::new();
        row.insert("id".to_owned(), RowValue::I64(7));
        row.insert("name".to_owned(), RowValue::Text("a\"b\\c\n".to_owned()));
        row.insert("note".to_owned(), RowValue::Null);
        let mut out = Vec::new();
        let written = write_ndjson_batch(&mut out, &[row]).await.unwrap();
        assert_eq!(written, 1);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"id\":7,\"name\":\"a\\\"b\\\\c\\n\",\"note\":null}\n"
        );
    }

    #[tokio::test]
    async fn ndjson_batch_flushes_in_bounded_chunks() {
        use std::pin::Pin;
        use std::task::{Context, Poll};

        struct CountingWriter {
            buf: Vec<u8>,
            writes: usize,
        }

        impl AsyncWrite for CountingWriter {
            fn poll_write(
                mut self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
                data: &[u8],
            ) -> Poll<std::io::Result<usize>> {
                self.writes += 1;
                self.buf.extend_from_slice(data);
                Poll::Ready(Ok(data.len()))
            }

            fn poll_flush(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<std::io::Result<()>> {
                Poll::Ready(Ok(()))
            }

            fn poll_shutdown(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<std::io::Result<()>> {
                Poll::Ready(Ok(()))
            }
        }

        let payload = "x".repeat(4096);
        let rows: Vec<RowMap> = (0..40)
            .map(|i| {
                let mut row = RowMap::new();
                row.insert("id".to_owned(), RowValue::I64(i));
                row.insert("payload".to_owned(), RowValue::Text(payload.clone()));
                row
            })
            .collect();
        let mut writer = CountingWriter {
            buf: Vec::new(),
            writes: 0,
        };
        let written = write_ndjson_batch(&mut writer, &rows).await.unwrap();
        assert_eq!(written, 40);
        assert!(
            writer.writes >= 2,
            "expected chunked writes for >64 KiB batch, got {}",
            writer.writes
        );
        let text = String::from_utf8(writer.buf).unwrap();
        assert_eq!(text.lines().count(), 40);
    }
}
