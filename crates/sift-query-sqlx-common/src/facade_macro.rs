//! Declarative macro that generates the typed backend facade (`*ExecutionPolicy`
//! and `*SiftQuery`) for portable `SQLx` backends (`SQLite`, `MySQL`/`MariaDB`).

/// Generates `<Policy>` and `<Executor>` wrapper types delegating to
/// [`PortableExecutor`](crate::PortableExecutor).
#[macro_export]
macro_rules! define_portable_facade {
    (
        backend_name: $backend_name:literal,
        backend: $backend:ty,
        policy: $policy:ident,
        executor: $executor:ident,
        pool: $pool:ty,
        pool_options: $pool_options:ty,
        connection: $connection:ty,
        row: $row:ty $(,)?
    ) => {
        #[derive(Debug, Clone, Copy)]
        #[non_exhaustive]
        pub struct $policy {
            pub timeout: ::std::time::Duration,
            /// Uses `COUNT(*) OVER()` to combine list and total-count into one
            /// round-trip on eligible queries (MySQL 8.0+ / SQLite 3.25+).
            pub window_count: bool,
        }

        impl Default for $policy {
            fn default() -> Self {
                Self {
                    timeout: ::std::time::Duration::from_secs(5),
                    window_count: false,
                }
            }
        }

        impl $policy {
            /// Builder-style setter: chain on `Self::default()` instead of
            /// struct literal syntax, which `#[non_exhaustive]` reserves.
            #[must_use]
            pub fn with_timeout(self, timeout: ::std::time::Duration) -> Self {
                Self { timeout, ..self }
            }

            #[must_use]
            pub fn with_window_count(self, window_count: bool) -> Self {
                Self {
                    window_count,
                    ..self
                }
            }
        }

        #[derive(Debug, Clone)]
        pub struct $executor {
            pub(crate) inner: $crate::PortableExecutor<$backend>,
        }

        impl $executor {
            #[must_use]
            pub fn new(pool: $pool) -> Self {
                Self {
                    inner: $crate::PortableExecutor::new(
                        pool,
                        $backend_name,
                        <$policy as Default>::default().timeout,
                    ),
                }
            }

            pub async fn connect(url: &str) -> Result<Self, ::sqlx::Error> {
                Ok(Self::new(<$pool>::connect(url).await?))
            }

            pub async fn connect_with(
                options: $pool_options,
                url: &str,
            ) -> Result<Self, ::sqlx::Error> {
                Ok(Self::new(options.connect(url).await?))
            }

            #[must_use]
            pub fn with_policy(
                mut self,
                policy: $crate::core::QueryPolicy,
                execution: $policy,
            ) -> Self {
                self.inner = self
                    .inner
                    .with_policy(policy, execution.timeout)
                    .with_window_count(execution.window_count);
                self
            }

            pub fn with_scan_concurrency(
                mut self,
                active: usize,
                waiting: usize,
            ) -> Result<Self, $crate::core::ConfigError> {
                self.inner = self.inner.with_scan_concurrency(active, waiting)?;
                Ok(self)
            }

            #[must_use]
            pub fn with_page_enricher<E>(mut self, enricher: E) -> Self
            where
                E: $crate::PageEnricher + 'static,
            {
                self.inner = self.inner.with_page_enricher(enricher);
                self
            }

            #[must_use]
            pub fn with_query_observer<O: $crate::QueryObserver + 'static>(
                mut self,
                observer: O,
            ) -> Self {
                self.inner = self.inner.with_query_observer(observer);
                self
            }

            #[must_use]
            pub fn with_slow_query_threshold(mut self, threshold: ::std::time::Duration) -> Self {
                self.inner = self.inner.with_slow_query_threshold(threshold);
                self
            }

            #[must_use]
            pub fn with_entity_slow_query_threshold<E: $crate::core::SearchEntity>(
                mut self,
                threshold: ::std::time::Duration,
            ) -> Self {
                self.inner = self.inner.with_entity_slow_query_threshold::<E>(threshold);
                self
            }

            pub fn clear_shape_cache(&self) {
                self.inner.clear_shape_cache();
            }

            pub fn parse<E: $crate::core::SearchEntity>(
                &self,
                raw: &$crate::core::RawParams,
            ) -> Result<$crate::core::UserQuery<E>, $crate::core::ParamError> {
                self.inner.parse(raw)
            }

            pub async fn search<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
            ) -> Result<$crate::Page<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner.search(query, scope).await
            }

            /// Executes a cursor page with one bounded list query. The query must use
            /// cursor paging (`cursor=` for the first page); COUNT and summaries are
            /// intentionally skipped.
            pub async fn search_cursor<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
            ) -> Result<$crate::CursorPage<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner.search_cursor(query, scope).await
            }

            pub async fn search_with_group_scope<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                group_scope: &$crate::core::GroupScope<E>,
            ) -> Result<$crate::Page<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner
                    .search_with_group_scope(query, scope, group_scope)
                    .await
            }

            pub async fn search_enriched<E, R>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                enricher: &R,
            ) -> Result<$crate::Page<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
                R: $crate::TypedPageEnricher<E>,
            {
                self.inner.search_enriched(query, scope, enricher).await
            }

            /// Executes a typed page with an optional server-owned HAVING scope and
            /// aggregate summaries.
            pub async fn search_typed_with_scopes<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                group_scope: &$crate::core::GroupScope<E>,
                options: Option<&$crate::core::SearchOptions<E>>,
            ) -> Result<$crate::Page<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner
                    .search_typed_with_scopes(query, scope, group_scope, options)
                    .await
            }

            /// Executes a typed page and returns requested aggregate summaries.
            pub async fn search_with<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                options: &$crate::core::SearchOptions<E>,
            ) -> Result<$crate::Page<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner.search_with(query, scope, options).await
            }

            pub async fn search_map<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
            ) -> Result<$crate::Page<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
            {
                self.inner.search_map(query, scope).await
            }

            /// Dynamic map equivalent of [`Self::search_cursor`].
            pub async fn search_map_cursor<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
            ) -> Result<$crate::CursorPage<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
            {
                self.inner.search_map_cursor(query, scope).await
            }

            pub async fn search_map_with_group_scope<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                group_scope: &$crate::core::GroupScope<E>,
            ) -> Result<$crate::Page<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
            {
                self.inner
                    .search_map_with_group_scope(query, scope, group_scope)
                    .await
            }

            pub async fn search_map_with_scopes<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                group_scope: &$crate::core::GroupScope<E>,
                options: Option<&$crate::core::SearchOptions<E>>,
            ) -> Result<$crate::Page<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
            {
                self.inner
                    .search_map_with_scopes(query, scope, group_scope, options)
                    .await
            }

            /// Executes a dynamic map page and returns requested aggregate summaries.
            pub async fn search_map_with<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                options: &$crate::core::SearchOptions<E>,
            ) -> Result<$crate::Page<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
            {
                self.inner.search_map_with(query, scope, options).await
            }

            pub async fn count<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
            ) -> Result<i64, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
            {
                self.inner.count(query, scope).await
            }

            /// Evaluates `SUM(field)` over the filtered entity without running a list query.
            pub async fn sum<E, T, K>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                field: $crate::core::FieldRef<E, T, K>,
            ) -> Result<Option<$crate::core::RowValue>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
                K: $crate::core::SummableKind,
            {
                self.inner.sum(query, scope, field).await
            }

            /// Executes a query after deriving its mandatory server scope from a
            /// trusted application context.
            pub async fn search_authorized<E, C, P>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                context: &C,
                provider: &P,
            ) -> Result<$crate::Page<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
                P: $crate::core::ScopeProvider<C, E>,
            {
                self.inner.search_authorized(query, context, provider).await
            }

            /// Dynamic map equivalent of [`Self::search_authorized`].
            pub async fn search_map_authorized<E, C, P>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                context: &C,
                provider: &P,
            ) -> Result<$crate::Page<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
                P: $crate::core::ScopeProvider<C, E>,
            {
                self.inner
                    .search_map_authorized(query, context, provider)
                    .await
            }

            /// Count equivalent of [`Self::search_authorized`].
            pub async fn count_authorized<E, C, P>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                context: &C,
                provider: &P,
            ) -> Result<i64, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
                P: $crate::core::ScopeProvider<C, E>,
            {
                self.inner.count_authorized(query, context, provider).await
            }

            pub async fn search_list<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
            ) -> Result<Vec<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner.search_list(query, scope).await
            }

            /// Executes a typed page on a caller-owned connection or transaction.
            pub async fn search_on<E>(
                &self,
                connection: &mut $connection,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
            ) -> Result<$crate::Page<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner.search_on(connection, query, scope).await
            }

            /// Executes a typed page with summaries on a caller-owned connection or
            /// transaction. The connection remains entirely under the caller's
            /// transaction lifecycle.
            pub async fn search_on_with<E>(
                &self,
                connection: &mut $connection,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                options: Option<&$crate::core::SearchOptions<E>>,
            ) -> Result<$crate::Page<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner
                    .search_on_with(connection, query, scope, options)
                    .await
            }

            /// Executes a dynamic map page on a caller-owned connection.
            pub async fn search_map_on<E>(
                &self,
                connection: &mut $connection,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
            ) -> Result<$crate::Page<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
            {
                self.inner.search_map_on(connection, query, scope).await
            }

            /// Executes a dynamic map page with summaries on a caller-owned
            /// connection or transaction.
            pub async fn search_map_on_with<E>(
                &self,
                connection: &mut $connection,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                options: Option<&$crate::core::SearchOptions<E>>,
            ) -> Result<$crate::Page<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity,
            {
                self.inner
                    .search_map_on_with(connection, query, scope, options)
                    .await
            }

            pub fn scan<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                policy: $crate::ScanPolicy,
            ) -> Result<$crate::ScanFuture<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity
                    + Send
                    + Unpin
                    + 'static
                    + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner.scan(query, scope, policy)
            }

            pub fn scan_stream<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                policy: $crate::ScanPolicy,
            ) -> Result<$crate::SearchStream<E>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity
                    + Send
                    + Unpin
                    + 'static
                    + for<'r> ::sqlx::FromRow<'r, $row>,
            {
                self.inner.scan_stream(query, scope, policy)
            }

            pub fn scan_map<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                policy: $crate::ScanPolicy,
            ) -> Result<$crate::ScanFuture<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + 'static,
            {
                self.inner.scan_map(query, scope, policy)
            }

            pub fn scan_map_stream<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                policy: $crate::ScanPolicy,
            ) -> Result<$crate::SearchStream<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + 'static,
            {
                self.inner.scan_map_stream(query, scope, policy)
            }

            pub fn scan_map_stream_with_scopes<E>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                group_scope: &$crate::core::GroupScope<E>,
                policy: $crate::ScanPolicy,
            ) -> Result<$crate::SearchStream<$crate::RowMap>, $crate::SearchError>
            where
                E: $crate::core::SearchEntity + Send + Unpin + 'static,
            {
                self.inner
                    .scan_map_stream_with_scopes(query, scope, group_scope, policy)
            }

            /// Executes bounded server-declared facets using the same filters,
            /// field-access policy, and authorization scope as the source query.
            pub async fn facets<E: $crate::core::SearchEntity>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                requests: &[$crate::core::FacetRequest],
            ) -> Result<Vec<$crate::core::FacetResult>, $crate::SearchError> {
                self.inner.facets(query, scope, requests).await
            }

            /// Executes bounded numeric bucket aggregations using the same filters,
            /// field-access policy, and authorization scope as the source query.
            pub async fn numeric_buckets<E: $crate::core::SearchEntity>(
                &self,
                query: impl $crate::core::QueryInput<E>,
                scope: &$crate::core::ServerScope<E>,
                requests: &[$crate::core::NumericBucketRequest<E>],
            ) -> Result<Vec<$crate::core::BucketResult>, $crate::SearchError> {
                self.inner.numeric_buckets(query, scope, requests).await
            }
        }
    };
}
