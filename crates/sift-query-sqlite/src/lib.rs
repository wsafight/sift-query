//! SQLite execution backend for `SiftQuery`.

use std::time::Duration;

use sift_query_core::{
    ConfigError, FieldRef, GroupScope, ParamError, QueryInput, QueryPolicy, RawParams, RowValue,
    ScopeProvider, SearchEntity, SearchOptions, ServerScope, SummableKind,
};
use sift_query_sqlx_common::PortableExecutor;
use sqlx::FromRow;
use sqlx::sqlite::{SqliteConnection, SqlitePool, SqlitePoolOptions, SqliteRow};

mod backend;
mod export;
mod router;
pub mod web {
    pub use sift_query_sqlx_common::web::*;
}

pub use backend::SqliteBackend;
pub use export::{CsvExporter, NdjsonExporter};
pub use router::SqlitePoolRouter;
pub use sift_query_sqlx_common::{
    BackendCapability, BackendCapabilitySet, BackendKind, PoolRouteError, PoolSelector,
    backend_capabilities,
};
pub use sift_query_sqlx_common::{
    CsvColumn, CsvExportDescriptor, CsvExportPolicy, CursorPage, DictionaryLabelLoader,
    NdjsonExportDescriptor, NdjsonExportPolicy,
    EnrichContext, ExportLimiter, ExtensionError, ExtensionFuture, Label, LabelEnricher,
    LabelFailurePolicy, LabelLoader, LabelTarget, MissingLabelPolicy, Page, PageEnricher,
    QueryObservation, QueryObserver, RowMap, SearchError, SummaryValue, TimeoutStage,
    TypedPageEnricher,
};
pub use sift_query_sqlx_common::{ScanFuture, ScanPolicy, SearchStream};

#[derive(Debug, Clone, Copy)]
pub struct SqliteExecutionPolicy {
    pub timeout: Duration,
}

impl Default for SqliteExecutionPolicy {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SqliteSiftQuery {
    pub(crate) inner: PortableExecutor<SqliteBackend>,
}

impl SqliteSiftQuery {
    #[must_use]
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            inner: PortableExecutor::new(pool, "sqlite", SqliteExecutionPolicy::default().timeout),
        }
    }

    pub async fn connect(url: &str) -> Result<Self, sqlx::Error> {
        Ok(Self::new(SqlitePool::connect(url).await?))
    }

    pub async fn connect_with(options: SqlitePoolOptions, url: &str) -> Result<Self, sqlx::Error> {
        Ok(Self::new(options.connect(url).await?))
    }

    #[must_use]
    pub fn with_policy(mut self, policy: QueryPolicy, execution: SqliteExecutionPolicy) -> Self {
        self.inner = self.inner.with_policy(policy, execution.timeout);
        self
    }

    pub fn with_scan_concurrency(
        mut self,
        active: usize,
        waiting: usize,
    ) -> Result<Self, ConfigError> {
        self.inner = self.inner.with_scan_concurrency(active, waiting)?;
        Ok(self)
    }

    #[must_use]
    pub fn with_page_enricher<E>(mut self, enricher: E) -> Self
    where
        E: PageEnricher + 'static,
    {
        self.inner = self.inner.with_page_enricher(enricher);
        self
    }

    #[must_use]
    pub fn with_query_observer<O: QueryObserver + 'static>(mut self, observer: O) -> Self {
        self.inner = self.inner.with_query_observer(observer);
        self
    }

    #[must_use]
    pub fn with_slow_query_threshold(mut self, threshold: Duration) -> Self {
        self.inner = self.inner.with_slow_query_threshold(threshold);
        self
    }

    #[must_use]
    pub fn with_entity_slow_query_threshold<E: SearchEntity>(
        mut self,
        threshold: Duration,
    ) -> Self {
        self.inner = self.inner.with_entity_slow_query_threshold::<E>(threshold);
        self
    }

    pub fn parse<E: SearchEntity>(
        &self,
        raw: &RawParams,
    ) -> Result<sift_query_core::UserQuery<E>, ParamError> {
        self.inner.parse(raw)
    }

    pub async fn search<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner.search(query, scope).await
    }

    /// Executes a cursor page with one bounded list query. The query must use
    /// cursor paging (`cursor=` for the first page); COUNT and summaries are
    /// intentionally skipped.
    pub async fn search_cursor<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<CursorPage<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner.search_cursor(query, scope).await
    }

    pub async fn search_with_group_scope<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner
            .search_with_group_scope(query, scope, group_scope)
            .await
    }

    pub async fn search_enriched<E, R>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        enricher: &R,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
        R: TypedPageEnricher<E>,
    {
        self.inner.search_enriched(query, scope, enricher).await
    }

    /// Executes a typed page with an optional server-owned HAVING scope and
    /// aggregate summaries.
    pub async fn search_typed_with_scopes<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
        options: Option<&SearchOptions<E>>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner
            .search_typed_with_scopes(query, scope, group_scope, options)
            .await
    }

    /// Executes a typed page and returns requested aggregate summaries.
    pub async fn search_with<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        options: &SearchOptions<E>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner.search_with(query, scope, options).await
    }

    pub async fn search_map<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        self.inner.search_map(query, scope).await
    }

    /// Dynamic map equivalent of [`Self::search_cursor`].
    pub async fn search_map_cursor<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<CursorPage<RowMap>, SearchError>
    where
        E: SearchEntity,
    {
        self.inner.search_map_cursor(query, scope).await
    }

    pub async fn search_map_with_group_scope<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        self.inner
            .search_map_with_group_scope(query, scope, group_scope)
            .await
    }

    pub async fn search_map_with_scopes<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
        options: Option<&SearchOptions<E>>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        self.inner
            .search_map_with_scopes(query, scope, group_scope, options)
            .await
    }

    /// Executes a dynamic map page and returns requested aggregate summaries.
    pub async fn search_map_with<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        options: &SearchOptions<E>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        self.inner.search_map_with(query, scope, options).await
    }

    pub async fn count<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<i64, SearchError>
    where
        E: SearchEntity,
    {
        self.inner.count(query, scope).await
    }

    /// Evaluates `SUM(field)` over the filtered entity without running a list query.
    pub async fn sum<E, T, K>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        field: FieldRef<E, T, K>,
    ) -> Result<Option<RowValue>, SearchError>
    where
        E: SearchEntity,
        K: SummableKind,
    {
        self.inner.sum(query, scope, field).await
    }

    /// Executes a query after deriving its mandatory server scope from a
    /// trusted application context.
    pub async fn search_authorized<E, C, P>(
        &self,
        query: impl QueryInput<E>,
        context: &C,
        provider: &P,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
        P: ScopeProvider<C, E>,
    {
        self.inner.search_authorized(query, context, provider).await
    }

    /// Dynamic map equivalent of [`Self::search_authorized`].
    pub async fn search_map_authorized<E, C, P>(
        &self,
        query: impl QueryInput<E>,
        context: &C,
        provider: &P,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
        P: ScopeProvider<C, E>,
    {
        self.inner
            .search_map_authorized(query, context, provider)
            .await
    }

    /// Count equivalent of [`Self::search_authorized`].
    pub async fn count_authorized<E, C, P>(
        &self,
        query: impl QueryInput<E>,
        context: &C,
        provider: &P,
    ) -> Result<i64, SearchError>
    where
        E: SearchEntity,
        P: ScopeProvider<C, E>,
    {
        self.inner.count_authorized(query, context, provider).await
    }

    pub async fn search_list<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<Vec<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner.search_list(query, scope).await
    }

    /// Executes a typed page on a caller-owned connection or transaction.
    pub async fn search_on<E>(
        &self,
        connection: &mut SqliteConnection,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner.search_on(connection, query, scope).await
    }

    /// Executes a typed page with summaries on a caller-owned connection or
    /// transaction. The connection remains entirely under the caller's
    /// transaction lifecycle.
    pub async fn search_on_with<E>(
        &self,
        connection: &mut SqliteConnection,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        options: Option<&SearchOptions<E>>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner
            .search_on_with(connection, query, scope, options)
            .await
    }

    /// Executes a dynamic map page on a caller-owned connection.
    pub async fn search_map_on<E>(
        &self,
        connection: &mut SqliteConnection,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        self.inner.search_map_on(connection, query, scope).await
    }

    /// Executes a dynamic map page with summaries on a caller-owned
    /// connection or transaction.
    pub async fn search_map_on_with<E>(
        &self,
        connection: &mut SqliteConnection,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        options: Option<&SearchOptions<E>>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        self.inner
            .search_map_on_with(connection, query, scope, options)
            .await
    }

    pub fn scan<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        policy: ScanPolicy,
    ) -> Result<ScanFuture<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner.scan(query, scope, policy)
    }

    pub fn scan_stream<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        policy: ScanPolicy,
    ) -> Result<SearchStream<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static + for<'r> FromRow<'r, SqliteRow>,
    {
        self.inner.scan_stream(query, scope, policy)
    }

    pub fn scan_map<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        policy: ScanPolicy,
    ) -> Result<ScanFuture<RowMap>, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static,
    {
        self.inner.scan_map(query, scope, policy)
    }

    pub fn scan_map_stream<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        policy: ScanPolicy,
    ) -> Result<SearchStream<RowMap>, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static,
    {
        self.inner.scan_map_stream(query, scope, policy)
    }

    pub fn scan_map_stream_with_scopes<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
        policy: ScanPolicy,
    ) -> Result<SearchStream<RowMap>, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static,
    {
        self.inner
            .scan_map_stream_with_scopes(query, scope, group_scope, policy)
    }
}
