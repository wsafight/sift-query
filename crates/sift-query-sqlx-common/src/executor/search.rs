use sift_query_core::{
    AggregateFn, FieldRef, GroupScope, QueryInput, QueryPlan, QueryTarget, RowValue, ScopeProvider,
    SearchEntity, SearchOptions, ServerScope, SummableKind,
};
use sqlx::{Database, FromRow};
use tokio::time::{timeout, timeout_at};

use super::{PortableExecutor, decode_map, decode_summaries};
use crate::{
    Backend, CursorPage, EnrichContext, ExtensionError, Page, RenderError, RenderedQuery, RowMap,
    SearchError, TimeoutStage, TypedPageEnricher, cursor_page_size, entity_cursor, map_cursor,
    summary_output_type,
};

impl<B: Backend> PortableExecutor<B>
where
    for<'c> &'c mut <B::Database as Database>::Connection:
        sqlx::Executor<'c, Database = B::Database>,
    <B::Database as Database>::Arguments: sqlx::IntoArguments<B::Database>,
{
    pub async fn search<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        self.observers
            .observe(
                E::META.entity_name,
                "search",
                self.search_typed_with_scopes_inner(
                    query,
                    scope,
                    &GroupScope::unrestricted(),
                    None,
                ),
                |page| page.data.len(),
            )
            .await
    }

    pub async fn search_cursor<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<CursorPage<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        self.observers
            .observe(
                E::META.entity_name,
                "search_cursor",
                async {
                    let mut plan = self.plan(query, scope, QueryTarget::TypedPage)?;
                    let size = cursor_page_size(&mut plan)?;
                    if plan.force_empty || size == 0 {
                        return Ok(CursorPage::empty());
                    }
                    let mut data = self.fetch_typed(self.renderer.render_list(&plan)?).await?;
                    let has_more = data.len() > size as usize;
                    if has_more {
                        data.truncate(size as usize);
                    }
                    let next_cursor = if has_more {
                        entity_cursor(&self.policy, &plan, data.last())?
                    } else {
                        None
                    };
                    Ok(CursorPage {
                        data,
                        next_cursor,
                        has_more,
                    })
                },
                |page| page.data.len(),
            )
            .await
    }

    pub async fn search_with_group_scope<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        self.search_typed_with_scopes(query, scope, group_scope, None)
            .await
    }

    pub async fn search_enriched<E, R>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        enricher: &R,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
        R: TypedPageEnricher<E>,
    {
        self.observers
            .observe(
                E::META.entity_name,
                "search_enriched",
                async {
                    let mut page = self.search(query, scope).await?;
                    let expected_rows = page.data.len();
                    page.data = timeout(
                        self.effective_timeout::<E>(),
                        enricher.enrich(
                            page.data,
                            EnrichContext {
                                entity_name: E::META.entity_name,
                                operation: "search_enriched",
                            },
                        ),
                    )
                    .await
                    .map_err(|_| SearchError::Timeout(TimeoutStage::Enrichment))??;
                    if page.data.len() != expected_rows {
                        return Err(SearchError::Extension(ExtensionError::rejected(
                            "typed_page_enricher",
                            "enrichment must preserve row count",
                        )));
                    }
                    Ok(page)
                },
                |page| page.data.len(),
            )
            .await
    }

    pub async fn search_typed_with_scopes<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
        options: Option<&SearchOptions<E>>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        self.observers
            .observe(
                E::META.entity_name,
                "search",
                self.search_typed_with_scopes_inner(query, scope, group_scope, options),
                |page| page.data.len(),
            )
            .await
    }

    async fn search_typed_with_scopes_inner<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
        options: Option<&SearchOptions<E>>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        let plan = self.plan_with_scopes(query, scope, group_scope, QueryTarget::TypedPage)?;
        if plan.force_empty {
            return Ok(Page::empty());
        }
        let list = (plan.paging.size > 0)
            .then(|| self.renderer.render_list(&plan))
            .transpose()?;
        let cluster = self.renderer.render_cluster(&plan, options)?;
        let deadline = self.deadline::<E>();
        let mut conn = timeout_at(deadline, self.pool.acquire())
            .await
            .map_err(|_| SearchError::Timeout(TimeoutStage::PoolAcquire))??;
        let data = match list {
            Some(rendered) => {
                let args = B::arguments(&rendered.binds)?;
                timeout_at(
                    deadline,
                    sqlx::query_as_with::<B::Database, E, _>(
                        sqlx::AssertSqlSafe(rendered.sql),
                        args,
                    )
                    .fetch_all(&mut *conn),
                )
                .await
                .map_err(|_| SearchError::Timeout(TimeoutStage::ListQuery))??
            }
            None => Vec::new(),
        };
        let cluster_args = B::arguments(&cluster.binds)?;
        let row = timeout_at(
            deadline,
            sqlx::query_with::<B::Database, _>(sqlx::AssertSqlSafe(cluster.sql), cluster_args)
                .fetch_one(&mut *conn),
        )
        .await
        .map_err(|_| SearchError::Timeout(TimeoutStage::ClusterQuery))??;
        let total_count = B::count(&row)?;
        let summaries = decode_summaries::<B, E>(&row, options, plan.meta)?;
        let next_cursor = if data.len() == plan.paging.size as usize {
            entity_cursor(&self.policy, &plan, data.last())?
        } else {
            None
        };
        Ok(Page {
            data,
            total_count,
            summaries,
            next_cursor,
        })
    }

    pub async fn search_with<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        options: &SearchOptions<E>,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        self.search_typed_with_scopes(query, scope, &GroupScope::unrestricted(), Some(options))
            .await
    }

    pub async fn search_map<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        self.observers
            .observe(
                E::META.entity_name,
                "search_map",
                self.search_map_with_scopes_inner(query, scope, &GroupScope::unrestricted(), None),
                |page| page.data.len(),
            )
            .await
    }

    pub async fn search_map_cursor<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<CursorPage<RowMap>, SearchError>
    where
        E: SearchEntity,
    {
        self.observers
            .observe(
                E::META.entity_name,
                "search_map_cursor",
                async {
                    let mut plan = self.plan(query, scope, QueryTarget::MapPage)?;
                    let size = cursor_page_size(&mut plan)?;
                    if plan.force_empty || size == 0 {
                        return Ok(CursorPage::empty());
                    }
                    let mut data = self
                        .fetch_raw_maps(self.renderer.render_list(&plan)?, &plan)
                        .await?;
                    let has_more = data.len() > size as usize;
                    if has_more {
                        data.truncate(size as usize);
                    }
                    let next_cursor = if has_more {
                        map_cursor(&self.policy, &plan, data.last())?
                    } else {
                        None
                    };
                    self.format_map_rows::<E>(&mut data)?;
                    let page = self
                        .extensions
                        .enrich_page(
                            E::META.entity_name,
                            "search_map_cursor",
                            Page {
                                data,
                                total_count: -1,
                                summaries: Vec::new(),
                                next_cursor: next_cursor.clone(),
                            },
                        )
                        .await
                        .map_err(SearchError::Extension)?;
                    Ok(CursorPage {
                        data: page.data,
                        next_cursor,
                        has_more,
                    })
                },
                |page| page.data.len(),
            )
            .await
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
        self.search_map_with_scopes(query, scope, group_scope, None)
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
        self.observers
            .observe(
                E::META.entity_name,
                "search_map",
                self.search_map_with_scopes_inner(query, scope, group_scope, options),
                |page| page.data.len(),
            )
            .await
    }

    async fn search_map_with_scopes_inner<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        group_scope: &GroupScope<E>,
        options: Option<&SearchOptions<E>>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        let plan = self.plan_with_scopes(query, scope, group_scope, QueryTarget::MapPage)?;
        if plan.force_empty {
            return Ok(Page::empty());
        }
        let list = (plan.paging.size > 0)
            .then(|| self.renderer.render_list(&plan))
            .transpose()?;
        let cluster = self.renderer.render_cluster(&plan, options)?;
        let deadline = self.deadline::<E>();
        let mut conn = timeout_at(deadline, self.pool.acquire())
            .await
            .map_err(|_| SearchError::Timeout(TimeoutStage::PoolAcquire))??;
        let mut data = match list {
            Some(rendered) => {
                let args = B::arguments(&rendered.binds)?;
                let rows = timeout_at(
                    deadline,
                    sqlx::query_with::<B::Database, _>(sqlx::AssertSqlSafe(rendered.sql), args)
                        .fetch_all(&mut *conn),
                )
                .await
                .map_err(|_| SearchError::Timeout(TimeoutStage::ListQuery))??;
                rows.iter()
                    .map(|row| decode_map::<B, E>(row, &plan))
                    .collect::<Result<Vec<_>, _>>()?
            }
            None => Vec::new(),
        };
        let cluster_args = B::arguments(&cluster.binds)?;
        let row = timeout_at(
            deadline,
            sqlx::query_with::<B::Database, _>(sqlx::AssertSqlSafe(cluster.sql), cluster_args)
                .fetch_one(&mut *conn),
        )
        .await
        .map_err(|_| SearchError::Timeout(TimeoutStage::ClusterQuery))??;
        let total_count = B::count(&row)?;
        let summaries = decode_summaries::<B, E>(&row, options, plan.meta)?;
        let next_cursor = if data.len() == plan.paging.size as usize {
            map_cursor(&self.policy, &plan, data.last())?
        } else {
            None
        };
        self.format_map_rows::<E>(&mut data)?;
        self.extensions
            .enrich_page(
                E::META.entity_name,
                "search_map",
                Page {
                    data,
                    total_count,
                    summaries,
                    next_cursor,
                },
            )
            .await
            .map_err(SearchError::Extension)
    }

    pub async fn search_map_with<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        options: &SearchOptions<E>,
    ) -> Result<Page<indexmap::IndexMap<String, RowValue>>, SearchError>
    where
        E: SearchEntity,
    {
        self.search_map_with_scopes(query, scope, &GroupScope::unrestricted(), Some(options))
            .await
    }

    pub async fn count<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<i64, SearchError>
    where
        E: SearchEntity,
    {
        self.observers
            .observe(
                E::META.entity_name,
                "count",
                self.count_inner(query, scope),
                |_| 0,
            )
            .await
    }

    async fn count_inner<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<i64, SearchError>
    where
        E: SearchEntity,
    {
        let plan = self.plan(query, scope, QueryTarget::Count)?;
        if plan.force_empty {
            return Ok(0);
        }
        self.fetch_count::<E>(self.renderer.render_count(&plan)?).await
    }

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
        self.observers
            .observe(
                E::META.entity_name,
                "sum",
                self.sum_inner(query, scope, field),
                |_| 0,
            )
            .await
    }

    async fn sum_inner<E, T, K>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        field: FieldRef<E, T, K>,
    ) -> Result<Option<RowValue>, SearchError>
    where
        E: SearchEntity,
        K: SummableKind,
    {
        let plan = self.plan(query, scope, QueryTarget::Sum)?;
        if plan.force_empty {
            return Ok(None);
        }
        let field_id = field.id();
        let meta_field = plan
            .meta
            .field(field_id)
            .ok_or(SearchError::Render(RenderError::UnknownField(field_id.0)))?;
        let output_type = summary_output_type(AggregateFn::Sum, meta_field.value_type)?;
        let rendered = self.renderer.render_sum(&plan, field_id)?;
        let args = B::arguments(&rendered.binds)?;
        let row = timeout(
            self.effective_timeout::<E>(),
            sqlx::query_with::<B::Database, _>(sqlx::AssertSqlSafe(rendered.sql), args)
                .fetch_one(&self.pool),
        )
        .await
        .map_err(|_| SearchError::Timeout(TimeoutStage::ClusterQuery))??;
        let value = B::decode_summary(&row, "sq_sum", output_type)?;
        Ok((!matches!(value, RowValue::Null)).then_some(value))
    }

    pub async fn search_authorized<E, C, P>(
        &self,
        query: impl QueryInput<E>,
        context: &C,
        provider: &P,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
        P: ScopeProvider<C, E>,
    {
        let scope = provider.scope(context)?;
        self.search(query, &scope).await
    }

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
        let scope = provider.scope(context)?;
        self.search_map(query, &scope).await
    }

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
        let scope = provider.scope(context)?;
        self.count(query, &scope).await
    }

    pub(crate) async fn fetch_typed<E>(&self, rendered: RenderedQuery) -> Result<Vec<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        let args = B::arguments(&rendered.binds)?;
        timeout(
            self.effective_timeout::<E>(),
            sqlx::query_as_with::<B::Database, E, _>(sqlx::AssertSqlSafe(rendered.sql), args)
                .fetch_all(&self.pool),
        )
        .await
        .map_err(|_| SearchError::Timeout(TimeoutStage::ListQuery))?
        .map_err(SearchError::Sql)
    }

    async fn fetch_raw_maps<E>(
        &self,
        rendered: RenderedQuery,
        plan: &QueryPlan<E>,
    ) -> Result<Vec<RowMap>, SearchError>
    where
        E: SearchEntity,
    {
        let args = B::arguments(&rendered.binds)?;
        let rows = timeout(
            self.effective_timeout::<E>(),
            sqlx::query_with::<B::Database, _>(sqlx::AssertSqlSafe(rendered.sql), args)
                .fetch_all(&self.pool),
        )
        .await
        .map_err(|_| SearchError::Timeout(TimeoutStage::ListQuery))??;
        rows.iter()
            .map(|row| decode_map::<B, E>(row, plan))
            .collect::<Result<Vec<_>, _>>()
    }

    async fn fetch_count<E: SearchEntity>(&self, rendered: RenderedQuery) -> Result<i64, SearchError> {
        let args = B::arguments(&rendered.binds)?;
        let row = timeout(
            self.effective_timeout::<E>(),
            sqlx::query_with::<B::Database, _>(sqlx::AssertSqlSafe(rendered.sql), args)
                .fetch_one(&self.pool),
        )
        .await
        .map_err(|_| SearchError::Timeout(TimeoutStage::ClusterQuery))??;
        B::count(&row)
    }
}
