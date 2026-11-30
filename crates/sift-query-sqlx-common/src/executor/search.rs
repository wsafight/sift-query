use sift_query_core::{
    GroupScope, QueryInput, QueryTarget, SearchEntity, SearchOptions, ServerScope,
};
use sqlx::{Database, FromRow};
use tokio::time::{timeout, timeout_at};

use super::{PortableExecutor, decode_summaries};
use crate::{
    Backend, CursorPage, EnrichContext, ExtensionError, Page, RenderedQuery, SearchError,
    TimeoutStage, TypedPageEnricher, cursor_page_size, entity_cursor,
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
                    self.deadline::<E>(),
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
                    let backward = plan.is_backward_cursor();
                    let had_cursor = matches!(
                        plan.paging.mode,
                        sift_query_core::PagingMode::Cursor(Some(_))
                    );
                    let mut data = self.fetch_typed(self.render_list(&plan)?).await?;
                    let overflow = data.len() > size as usize;
                    if overflow {
                        data.truncate(size as usize);
                    }
                    if backward {
                        data.reverse();
                    }
                    let (has_more, has_prev) = if backward {
                        (!data.is_empty(), overflow)
                    } else {
                        (overflow, had_cursor && !data.is_empty())
                    };
                    let next_cursor = if has_more {
                        crate::entity_cursor_with_direction(
                            &self.policy,
                            &plan,
                            data.last(),
                            sift_query_core::CursorDirection::Forward,
                        )?
                    } else {
                        None
                    };
                    let prev_cursor = if has_prev {
                        crate::entity_cursor_with_direction(
                            &self.policy,
                            &plan,
                            data.first(),
                            sift_query_core::CursorDirection::Backward,
                        )?
                    } else {
                        None
                    };
                    Ok(CursorPage::new(data, next_cursor, has_more)
                        .with_prev(prev_cursor, has_prev))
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
                    let deadline = self.deadline::<E>();
                    let mut page = self
                        .search_typed_with_scopes_inner(
                            query,
                            scope,
                            &GroupScope::unrestricted(),
                            None,
                            deadline,
                        )
                        .await?;
                    let expected_rows = page.data.len();
                    page.data = timeout_at(
                        deadline,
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
                self.search_typed_with_scopes_inner(
                    query,
                    scope,
                    group_scope,
                    options,
                    self.deadline::<E>(),
                ),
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
        deadline: tokio::time::Instant,
    ) -> Result<Page<E>, SearchError>
    where
        E: SearchEntity + Send + Unpin + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        let plan = self.plan_with_scopes(query, scope, group_scope, QueryTarget::TypedPage)?;
        if plan.force_empty {
            return Ok(Page::empty());
        }
        if self.window_count && options.is_none() && self.renderer.supports_window_count(&plan) {
            let window = self
                .renderer
                .render_window_list_cached(&self.template_cache, &plan)?;
            let mut conn = timeout_at(deadline, self.pool.acquire())
                .await
                .map_err(|_| SearchError::Timeout(TimeoutStage::PoolAcquire))??;
            let args = B::arguments(&window.binds)?;
            let rows = timeout_at(
                deadline,
                sqlx::query_with::<B::Database, _>(sqlx::AssertSqlSafe(window.sql), args)
                    .fetch_all(&mut *conn),
            )
            .await
            .map_err(|_| SearchError::Timeout(TimeoutStage::ListQuery))??;
            if let Some(first) = rows.first() {
                let total_count = B::count(first)?;
                let data = rows
                    .iter()
                    .map(E::from_row)
                    .collect::<Result<Vec<_>, _>>()?;
                let next_cursor = if data.len() == plan.paging.size as usize {
                    entity_cursor(&self.policy, &plan, data.last())?
                } else {
                    None
                };
                return Ok(Page {
                    data,
                    total_count,
                    summaries: Vec::new(),
                    next_cursor,
                });
            }
            let cluster = self.render_cluster(&plan, None)?;
            let cluster_args = B::arguments(&cluster.binds)?;
            let row = timeout_at(
                deadline,
                sqlx::query_with::<B::Database, _>(sqlx::AssertSqlSafe(cluster.sql), cluster_args)
                    .fetch_one(&mut *conn),
            )
            .await
            .map_err(|_| SearchError::Timeout(TimeoutStage::ClusterQuery))??;
            let total_count = B::count(&row)?;
            return Ok(Page {
                data: Vec::new(),
                total_count,
                summaries: Vec::new(),
                next_cursor: None,
            });
        }
        let list = (plan.paging.size > 0)
            .then(|| self.render_list(&plan))
            .transpose()?;
        let cluster = self.render_cluster(&plan, options)?;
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

    pub(crate) async fn fetch_typed<E>(
        &self,
        rendered: RenderedQuery,
    ) -> Result<Vec<E>, SearchError>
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
}
