//! Shared `SQLx` execution engine for portable backends (MySQL, SQLite).

mod analytics;
mod connection;
mod scan;
mod search;
mod search_map;

use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Duration;

use sift_query_core::{
    ConfigError, GroupScope, ParamError, ParamParser, QueryInput, QueryPlan, QueryPolicy,
    QueryTarget, RawParams, RowValue, SearchEntity, SearchOptions, ServerScope,
};
use sqlx::{Database, Pool};
use tokio::io::AsyncWrite;
use tokio::sync::Semaphore;
use tokio::time::Instant;

use crate::{
    Backend, CsvColumn, CsvExportPolicy, ExportLimiter, Extensions, NdjsonExportPolicy, Observers,
    PageEnricher, QueryObserver, Renderer, RowMap, ScanPolicy, SearchError, SummaryValue,
    TimeoutStage, default_scan_gates, export_csv_stream_until, export_ndjson_stream_until,
    resolve_export_columns, summary_output_type, validate_export_policy,
};

/// Generic `SQLx` query executor shared by portable backends implementing [`Backend`].
#[derive(Debug)]
pub struct PortableExecutor<B: Backend> {
    pub(crate) pool: Pool<B::Database>,
    pub(crate) policy: QueryPolicy,
    pub(crate) timeout: Duration,
    pub(crate) window_count: bool,
    pub(crate) renderer: Renderer,
    pub(crate) template_cache: Arc<crate::template::TemplateCache>,
    pub(crate) scan_gate: Arc<Semaphore>,
    pub(crate) scan_wait_gate: Arc<Semaphore>,
    pub(crate) extensions: Extensions,
    pub(crate) observers: Observers,
    _backend: PhantomData<fn() -> B>,
}

impl<B: Backend> Clone for PortableExecutor<B> {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            policy: self.policy.clone(),
            timeout: self.timeout,
            window_count: self.window_count,
            renderer: self.renderer,
            template_cache: Arc::clone(&self.template_cache),
            scan_gate: Arc::clone(&self.scan_gate),
            scan_wait_gate: Arc::clone(&self.scan_wait_gate),
            extensions: self.extensions.clone(),
            observers: self.observers.clone(),
            _backend: PhantomData,
        }
    }
}

impl<B: Backend> PortableExecutor<B> {
    #[must_use]
    pub fn new(pool: Pool<B::Database>, backend_name: &'static str, timeout: Duration) -> Self {
        let (scan_gate, scan_wait_gate) = default_scan_gates();
        Self {
            pool,
            policy: QueryPolicy::default(),
            timeout,
            window_count: false,
            renderer: Renderer::new(B::DIALECT),
            template_cache: Arc::new(crate::template::TemplateCache::default_bounded()),
            scan_gate,
            scan_wait_gate,
            extensions: Extensions::default(),
            observers: Observers::default().with_backend(backend_name),
            _backend: PhantomData,
        }
    }

    #[must_use]
    pub fn with_policy(mut self, policy: QueryPolicy, timeout: Duration) -> Self {
        self.policy = policy;
        self.timeout = timeout;
        self
    }

    #[must_use]
    pub fn with_window_count(mut self, window_count: bool) -> Self {
        self.window_count = window_count;
        self
    }

    pub fn with_scan_concurrency(
        mut self,
        active: usize,
        waiting: usize,
    ) -> Result<Self, ConfigError> {
        if active == 0 || active > 1024 || waiting > 16_384 {
            return Err(ConfigError::Invalid(
                "invalid scan concurrency budget".to_owned(),
            ));
        }
        self.scan_gate = Arc::new(Semaphore::new(active));
        self.scan_wait_gate = Arc::new(Semaphore::new(waiting));
        Ok(self)
    }

    #[must_use]
    pub fn with_page_enricher<E>(mut self, enricher: E) -> Self
    where
        E: PageEnricher + 'static,
    {
        self.extensions.push_page_enricher(enricher);
        self
    }

    #[must_use]
    pub fn with_query_observer<O: QueryObserver + 'static>(mut self, observer: O) -> Self {
        self.observers = self.observers.with_query_observer(observer);
        self
    }

    #[must_use]
    pub fn with_slow_query_threshold(mut self, threshold: Duration) -> Self {
        self.observers = self.observers.with_slow_query_threshold(threshold);
        self
    }

    #[must_use]
    pub fn with_entity_slow_query_threshold<E: SearchEntity>(
        mut self,
        threshold: Duration,
    ) -> Self {
        self.observers = self
            .observers
            .with_entity_slow_query_threshold::<E>(threshold);
        self
    }

    pub fn parse<E: SearchEntity>(
        &self,
        raw: &RawParams,
    ) -> Result<sift_query_core::UserQuery<E>, ParamError> {
        ParamParser::new(&self.policy)?.parse(raw)
    }

    #[must_use]
    pub fn policy(&self) -> &QueryPolicy {
        &self.policy
    }

    #[must_use]
    pub fn observers(&self) -> &Observers {
        &self.observers
    }

    #[must_use]
    pub fn extensions(&self) -> &Extensions {
        &self.extensions
    }

    pub fn clear_shape_cache(&self) {
        self.template_cache.clear();
    }

    pub(crate) fn render_list<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
    ) -> Result<crate::RenderedQuery, crate::RenderError> {
        self.renderer.render_list_cached(&self.template_cache, plan)
    }

    pub(crate) fn render_count<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
    ) -> Result<crate::RenderedQuery, crate::RenderError> {
        self.renderer
            .render_count_cached(&self.template_cache, plan)
    }

    pub(crate) fn render_cluster<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        options: Option<&SearchOptions<E>>,
    ) -> Result<crate::RenderedQuery, crate::RenderError> {
        self.renderer
            .render_cluster_cached(&self.template_cache, plan, options)
    }

    pub(crate) fn render_sum<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        field_id: sift_query_core::FieldId,
    ) -> Result<crate::RenderedQuery, crate::RenderError> {
        self.renderer
            .render_sum_cached(&self.template_cache, plan, field_id)
    }

    pub(crate) fn plan_with_scopes<E: SearchEntity>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
        target: QueryTarget,
    ) -> Result<QueryPlan<E>, SearchError> {
        let query = query.into_user_query(&self.policy)?;
        Ok(QueryPlan::new_with_scopes(
            &query,
            scope,
            group_scope,
            target,
        )?)
    }

    pub(crate) fn plan<E: SearchEntity>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        target: QueryTarget,
    ) -> Result<QueryPlan<E>, SearchError> {
        self.plan_with_scopes(query, scope, &GroupScope::unrestricted(), target)
    }

    pub(crate) fn effective_timeout<E: SearchEntity>(&self) -> Duration {
        let entity_timeout = Duration::from_millis(E::META.limits.timeout_ms);
        self.timeout.min(entity_timeout)
    }

    pub(crate) fn deadline<E: SearchEntity>(&self) -> Instant {
        Instant::now() + self.effective_timeout::<E>()
    }

    pub(crate) fn format_map_rows<E: SearchEntity>(
        &self,
        rows: &mut [RowMap],
    ) -> Result<(), SearchError> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut error = None;
        self.policy.for_each_codec_binding::<E>(|field, codec| {
            if error.is_some() {
                return;
            }
            for row in rows.iter_mut() {
                if let Some(value) = row.get_mut(field.public_name) {
                    let current = std::mem::replace(value, RowValue::Null);
                    match codec.format_result(field, current) {
                        Ok(formatted) => *value = formatted,
                        Err(reason) => {
                            error = Some(SearchError::Decode {
                                column: field.public_name.to_owned(),
                                reason,
                            });
                            return;
                        }
                    }
                }
            }
        })?;
        if let Some(error) = error {
            return Err(error);
        }
        Ok(())
    }

    pub async fn export_csv<E, W>(
        &self,
        policy: CsvExportPolicy,
        configured_columns: &[CsvColumn],
        limiter: Option<&ExportLimiter>,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        writer: &mut W,
    ) -> Result<u32, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static,
        W: AsyncWrite + Unpin,
        for<'c> &'c mut <B::Database as Database>::Connection:
            sqlx::Executor<'c, Database = B::Database>,
        <B::Database as Database>::Arguments: sqlx::IntoArguments<B::Database>,
    {
        validate_export_policy(policy.max_rows, policy.timeout, policy.batch_size)?;
        let deadline = Instant::now()
            .checked_add(policy.timeout)
            .unwrap_or_else(Instant::now);
        let _permit = match limiter {
            Some(limiter) => Some(limiter.acquire_until(deadline).await?),
            None => None,
        };
        let query = query.into_user_query(&self.policy)?;
        let plan = QueryPlan::new(&query, scope, QueryTarget::MapPage)?;
        let columns = resolve_export_columns::<E>(&plan, configured_columns)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(SearchError::Timeout(TimeoutStage::Export));
        }
        let rows = self.scan_map_stream(
            &query,
            scope,
            ScanPolicy::default()
                .with_max_rows(policy.max_rows)
                .with_batch_size(policy.batch_size)
                .with_timeout(remaining.min(policy.timeout)),
        )?;
        export_csv_stream_until::<E, W>(
            policy,
            &columns,
            &self.observers,
            &self.extensions,
            rows,
            writer,
            deadline,
        )
        .await
    }

    pub async fn export_ndjson<E, W>(
        &self,
        policy: NdjsonExportPolicy,
        limiter: Option<&ExportLimiter>,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        writer: &mut W,
    ) -> Result<u32, SearchError>
    where
        E: SearchEntity + Send + Unpin + 'static,
        W: AsyncWrite + Unpin,
        for<'c> &'c mut <B::Database as Database>::Connection:
            sqlx::Executor<'c, Database = B::Database>,
        <B::Database as Database>::Arguments: sqlx::IntoArguments<B::Database>,
    {
        validate_export_policy(policy.max_rows, policy.timeout, policy.batch_size)?;
        let deadline = Instant::now()
            .checked_add(policy.timeout)
            .unwrap_or_else(Instant::now);
        let _permit = match limiter {
            Some(limiter) => Some(limiter.acquire_until(deadline).await?),
            None => None,
        };
        let query = query.into_user_query(&self.policy)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(SearchError::Timeout(TimeoutStage::Export));
        }
        let rows = self.scan_map_stream(
            &query,
            scope,
            ScanPolicy::default()
                .with_max_rows(policy.max_rows)
                .with_batch_size(policy.batch_size)
                .with_timeout(remaining.min(policy.timeout)),
        )?;
        export_ndjson_stream_until::<E, W>(
            policy,
            &self.observers,
            &self.extensions,
            rows,
            writer,
            deadline,
        )
        .await
    }
}

pub(crate) fn decode_summaries<B: Backend, E: SearchEntity>(
    row: &<B::Database as Database>::Row,
    options: Option<&SearchOptions<E>>,
    meta: &'static sift_query_core::EntityMeta,
) -> Result<Vec<SummaryValue>, SearchError> {
    let Some(options) = options else {
        return Ok(Vec::new());
    };
    options
        .requests()
        .iter()
        .enumerate()
        .map(|(index, request)| {
            let field = meta
                .field(request.field)
                .ok_or_else(|| SearchError::Decode {
                    column: format!("sq_{index}"),
                    reason: "unknown summary field".to_owned(),
                })?;
            let value_type = summary_output_type(request.function, request.input_type)?;
            let value = B::decode_summary(row, &format!("sq_{index}"), value_type)?;
            Ok(SummaryValue {
                field: field.public_name,
                function: request.function,
                value_type,
                value: (!matches!(value, RowValue::Null)).then_some(value),
            })
        })
        .collect()
}

pub(crate) fn decode_map<B: Backend, E: SearchEntity>(
    row: &<B::Database as Database>::Row,
    plan: &QueryPlan<E>,
) -> Result<RowMap, SearchError> {
    let mut output = indexmap::IndexMap::with_capacity(plan.projection.len());
    for (index, field_id) in plan.projection.iter().enumerate() {
        let field = plan.meta.field(*field_id).ok_or(SearchError::Decode {
            column: field_id.0.to_string(),
            reason: "unknown field".to_owned(),
        })?;
        let alias = field.result_alias.ok_or(SearchError::Decode {
            column: field.public_name.to_owned(),
            reason: "missing result alias".to_owned(),
        })?;
        output.insert(
            field.public_name.to_owned(),
            B::decode_index(row, index, alias, field.value_type)?,
        );
    }
    Ok(output)
}
