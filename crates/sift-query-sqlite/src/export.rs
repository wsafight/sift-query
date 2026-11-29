use sift_query_core::{ConfigError, QueryInput, SearchEntity, ServerScope};
use sift_query_sqlx_common::{ExportLimiter, write_csv_page, write_ndjson_page};
use tokio::io::AsyncWrite;

use crate::{
    CsvColumn, CsvExportPolicy, NdjsonExportPolicy, Page, RowMap, SearchError, SqliteSiftQuery,
};

#[derive(Debug, Clone)]
pub struct CsvExporter {
    policy: CsvExportPolicy,
    columns: Vec<CsvColumn>,
    limiter: Option<ExportLimiter>,
}

impl CsvExporter {
    #[must_use]
    pub const fn new(policy: CsvExportPolicy) -> Self {
        Self {
            policy,
            columns: Vec::new(),
            limiter: None,
        }
    }

    #[must_use]
    pub const fn policy(&self) -> CsvExportPolicy {
        self.policy
    }

    #[must_use]
    pub fn with_columns(mut self, columns: impl IntoIterator<Item = CsvColumn>) -> Self {
        self.columns = columns.into_iter().collect();
        self
    }

    pub fn with_concurrency(mut self, maximum: usize) -> Result<Self, ConfigError> {
        self.limiter = Some(ExportLimiter::new(maximum)?);
        Ok(self)
    }

    pub async fn write_page<W>(
        &self,
        writer: &mut W,
        page: &Page<RowMap>,
    ) -> Result<u32, SearchError>
    where
        W: AsyncWrite + Unpin,
    {
        write_csv_page(
            self.policy,
            &self.columns,
            self.limiter.as_ref(),
            writer,
            page,
        )
        .await
    }

    pub async fn export<E, W>(
        &self,
        search: &SqliteSiftQuery,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        writer: &mut W,
    ) -> Result<u32, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static,
        W: AsyncWrite + Unpin,
    {
        search
            .inner
            .export_csv(
                self.policy,
                &self.columns,
                self.limiter.as_ref(),
                query,
                scope,
                writer,
            )
            .await
    }
}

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

    pub fn with_concurrency(mut self, maximum: usize) -> Result<Self, ConfigError> {
        self.limiter = Some(ExportLimiter::new(maximum)?);
        Ok(self)
    }

    pub async fn write_page<W>(
        &self,
        writer: &mut W,
        page: &Page<RowMap>,
    ) -> Result<u32, SearchError>
    where
        W: AsyncWrite + Unpin,
    {
        write_ndjson_page(self.policy, self.limiter.as_ref(), writer, page).await
    }

    pub async fn export<E, W>(
        &self,
        search: &SqliteSiftQuery,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        writer: &mut W,
    ) -> Result<u32, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static,
        W: AsyncWrite + Unpin,
    {
        search
            .inner
            .export_ndjson(self.policy, self.limiter.as_ref(), query, scope, writer)
            .await
    }
}
