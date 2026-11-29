use futures_util::StreamExt;
use sift_query_core::{QueryInput, SearchEntity, ServerScope};
pub use sift_query_sqlx_common::{NdjsonExportDescriptor, NdjsonExportPolicy};
use sift_query_sqlx_common::{
    ExportLimiter, validate_export_policy, write_ndjson_batch, write_ndjson_page,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout_at};

use super::map_csv_error;
use crate::{Page, PgSearchError, PgSiftQuery, RowMap, ScanPolicy};

#[derive(Debug, Clone)]
pub struct NdjsonExporter {
    policy: NdjsonExportPolicy,
    limiter: Option<ExportLimiter>,
}

impl NdjsonExporter {
    #[must_use]
    pub const fn new(policy: NdjsonExportPolicy) -> Self {
        Self {
            policy,
            limiter: None,
        }
    }

    #[must_use]
    pub const fn policy(&self) -> NdjsonExportPolicy {
        self.policy
    }

    pub fn with_concurrency(
        mut self,
        maximum: usize,
    ) -> Result<Self, sift_query_core::ConfigError> {
        self.limiter = Some(ExportLimiter::new(maximum)?);
        Ok(self)
    }

    pub async fn write_page<W>(
        &self,
        writer: &mut W,
        page: &Page<RowMap>,
    ) -> Result<u32, PgSearchError>
    where
        W: AsyncWrite + Unpin,
    {
        write_ndjson_page(self.policy, self.limiter.as_ref(), writer, page)
            .await
            .map_err(map_csv_error)
    }

    pub async fn export<E, W>(
        &self,
        search: &PgSiftQuery,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        writer: &mut W,
    ) -> Result<u32, PgSearchError>
    where
        E: SearchEntity + Send + Unpin + 'static,
        W: AsyncWrite + Unpin,
    {
        validate_export_policy(
            self.policy.max_rows,
            self.policy.timeout,
            self.policy.batch_size,
        )
        .map_err(map_csv_error)?;
        let deadline = Instant::now()
            .checked_add(self.policy.timeout)
            .unwrap_or_else(Instant::now);
        let _permit = match &self.limiter {
            Some(limiter) => Some(limiter.acquire_until(deadline).await.map_err(map_csv_error)?),
            None => None,
        };
        let query = query.into_user_query(&search.policy)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(PgSearchError::Timeout(crate::TimeoutStage::Export));
        }
        let mut rows = search.scan_map_stream(
            &query,
            scope,
            ScanPolicy {
                max_rows: self.policy.max_rows,
                batch_size: self.policy.batch_size,
                timeout: remaining.min(self.policy.timeout),
            },
        )?;
        let policy = self.policy;
        let export = async {
            timeout_at(deadline, async {
                let mut count = 0_u32;
                let mut batch = Vec::with_capacity(policy.batch_size as usize);
                while let Some(row) = rows.next().await {
                    batch.push(row?);
                    if batch.len() == policy.batch_size as usize {
                        count += write_enriched_batch::<E, W>(
                            search,
                            writer,
                            std::mem::take(&mut batch),
                        )
                        .await?;
                    }
                }
                if !batch.is_empty() {
                    count += write_enriched_batch::<E, W>(search, writer, batch).await?;
                }
                writer.flush().await.map_err(PgSearchError::ExportIo)?;
                Ok(count)
            })
            .await
            .map_err(|_| PgSearchError::Timeout(crate::TimeoutStage::Export))?
        };
        search
            .observe::<E, _>("ndjson_export", export, |count| *count as usize)
            .await
    }
}

async fn write_enriched_batch<E, W>(
    search: &PgSiftQuery,
    writer: &mut W,
    rows: Vec<RowMap>,
) -> Result<u32, PgSearchError>
where
    E: SearchEntity,
    W: AsyncWrite + Unpin,
{
    let page = search
        .extensions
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
        .map_err(PgSearchError::Extension)?;
    write_ndjson_batch(writer, &page.data)
        .await
        .map_err(map_csv_error)
}
