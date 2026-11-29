//! Declarative macro that generates `CsvExporter` and `NdjsonExporter` wrappers
//! for portable `SQLx` backends (`SQLite`, `MySQL`/`MariaDB`).

/// Generates backend-specific `CsvExporter` and `NdjsonExporter` types that
/// delegate to [`PortableExecutor`](crate::PortableExecutor).
#[macro_export]
macro_rules! define_portable_exporters {
    ($executor:ty) => {
        #[derive(Debug, Clone)]
        pub struct CsvExporter {
            policy: $crate::CsvExportPolicy,
            columns: Vec<$crate::CsvColumn>,
            limiter: Option<$crate::ExportLimiter>,
        }

        impl CsvExporter {
            #[must_use]
            pub const fn new(policy: $crate::CsvExportPolicy) -> Self {
                Self {
                    policy,
                    columns: Vec::new(),
                    limiter: None,
                }
            }

            #[must_use]
            pub const fn policy(&self) -> $crate::CsvExportPolicy {
                self.policy
            }

            #[must_use]
            pub fn with_columns(
                mut self,
                columns: impl IntoIterator<Item = $crate::CsvColumn>,
            ) -> Self {
                self.columns = columns.into_iter().collect();
                self
            }

            pub fn with_concurrency(
                mut self,
                maximum: usize,
            ) -> Result<Self, $crate::core::ConfigError> {
                self.limiter = Some($crate::ExportLimiter::new(maximum)?);
                Ok(self)
            }

            pub async fn write_page<W>(
                &self,
                writer: &mut W,
                page: &$crate::Page<$crate::RowMap>,
            ) -> Result<u32, $crate::SearchError>
            where
                W: ::tokio::io::AsyncWrite + Unpin,
            {
                $crate::write_csv_page(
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
                search: &$executor,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                writer: &mut W,
            ) -> Result<u32, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + 'static,
                W: ::tokio::io::AsyncWrite + Unpin,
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
            policy: $crate::NdjsonExportPolicy,
            limiter: Option<$crate::ExportLimiter>,
        }

        impl NdjsonExporter {
            #[must_use]
            pub const fn new(policy: $crate::NdjsonExportPolicy) -> Self {
                Self {
                    policy,
                    limiter: None,
                }
            }

            #[must_use]
            pub const fn policy(&self) -> $crate::NdjsonExportPolicy {
                self.policy
            }

            pub fn with_concurrency(
                mut self,
                maximum: usize,
            ) -> Result<Self, $crate::core::ConfigError> {
                self.limiter = Some($crate::ExportLimiter::new(maximum)?);
                Ok(self)
            }

            pub async fn write_page<W>(
                &self,
                writer: &mut W,
                page: &$crate::Page<$crate::RowMap>,
            ) -> Result<u32, $crate::SearchError>
            where
                W: ::tokio::io::AsyncWrite + Unpin,
            {
                $crate::write_ndjson_page(self.policy, self.limiter.as_ref(), writer, page).await
            }

            pub async fn export<E, W>(
                &self,
                search: &$executor,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                writer: &mut W,
            ) -> Result<u32, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + 'static,
                W: ::tokio::io::AsyncWrite + Unpin,
            {
                search
                    .inner
                    .export_ndjson(self.policy, self.limiter.as_ref(), query, scope, writer)
                    .await
            }
        }
    };
}
