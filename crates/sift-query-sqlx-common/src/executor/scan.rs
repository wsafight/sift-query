use std::sync::Arc;

use async_stream::try_stream;
use futures_util::TryStreamExt;
use sift_query_core::{GroupScope, QueryInput, QueryTarget, SearchEntity, ServerScope};
use sqlx::{AssertSqlSafe, Database, FromRow};
use tokio::time::{Instant, timeout_at};

use super::{PortableExecutor, decode_map};
use crate::{
    Backend, RowMap, ScanFuture, ScanPolicy, SearchError, SearchStream, TimeoutStage, bound_scan,
    bound_scan_with, scan_plan,
};

impl<B: Backend> PortableExecutor<B>
where
    for<'c> &'c mut <B::Database as Database>::Connection:
        sqlx::Executor<'c, Database = B::Database>,
    <B::Database as Database>::Arguments: sqlx::IntoArguments<B::Database>,
{
    pub fn scan<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        policy: ScanPolicy,
    ) -> Result<ScanFuture<E>, SearchError>
    where
        E: SearchEntity
            + Send
            + Unpin
            + 'static
            + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        let stream = self.scan_stream(query, scope, policy)?;
        Ok(Box::pin(stream.try_collect()))
    }

    pub fn scan_stream<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        policy: ScanPolicy,
    ) -> Result<SearchStream<E>, SearchError>
    where
        E: SearchEntity
            + Send
            + Unpin
            + 'static
            + for<'r> FromRow<'r, <B::Database as Database>::Row>,
    {
        self.observers
            .observe_stream(E::META.entity_name, "scan", || {
                let policy = policy.validate()?;
                let plan = scan_plan(self.plan(query, scope, QueryTarget::TypedList)?, policy)?;
                if plan.force_empty || plan.paging.size == 0 {
                    return Ok(self.bound_scan(Box::pin(futures_util::stream::empty()), policy));
                }
                let rendered = self.renderer.render_list(&plan)?;
                let args = B::arguments(&rendered.binds)?;
                let pool = self.pool.clone();
                Ok(bound_scan_with(
                    Arc::clone(&self.scan_gate),
                    Arc::clone(&self.scan_wait_gate),
                    policy,
                    move |deadline: Instant| {
                        Box::pin(try_stream! {
                            let mut connection = timeout_at(deadline, pool.acquire())
                                .await
                                .map_err(|_| SearchError::Timeout(TimeoutStage::PoolAcquire))??;
                            connection.close_on_drop();
                            let mut rows = sqlx::query_as_with::<B::Database, E, _>(
                                AssertSqlSafe(rendered.sql),
                                args,
                            )
                            .fetch(&mut *connection);
                            while let Some(row) = rows.try_next().await? {
                                yield row;
                            }
                            drop(rows);
                            let _ = timeout_at(deadline, connection.return_to_pool()).await;
                        })
                    },
                ))
            })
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
        let stream = self.scan_map_stream(query, scope, policy)?;
        Ok(Box::pin(stream.try_collect()))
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
        self.scan_map_stream_with_scopes(query, scope, &GroupScope::unrestricted(), policy)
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
        self.observers
            .observe_stream(E::META.entity_name, "scan_map", || {
                let policy = policy.validate()?;
                let plan = scan_plan(
                    self.plan_with_scopes(query, scope, group_scope, QueryTarget::MapPage)?,
                    policy,
                )?;
                if plan.force_empty || plan.paging.size == 0 {
                    return Ok(self.bound_scan(Box::pin(futures_util::stream::empty()), policy));
                }
                let rendered = self.renderer.render_list(&plan)?;
                let args = B::arguments(&rendered.binds)?;
                let pool = self.pool.clone();
                let executor = self.clone();
                Ok(bound_scan_with(
                    Arc::clone(&self.scan_gate),
                    Arc::clone(&self.scan_wait_gate),
                    policy,
                    move |deadline: Instant| {
                        Box::pin(try_stream! {
                            let mut connection = timeout_at(deadline, pool.acquire())
                                .await
                                .map_err(|_| SearchError::Timeout(TimeoutStage::PoolAcquire))??;
                            connection.close_on_drop();
                            let mut rows = sqlx::query_with::<B::Database, _>(
                                AssertSqlSafe(rendered.sql),
                                args,
                            )
                            .fetch(&mut *connection);
                            while let Some(row) = rows.try_next().await? {
                                let mut row = decode_map::<B, E>(&row, &plan)?;
                                executor.format_map_rows::<E>(std::slice::from_mut(&mut row))?;
                                yield row;
                            }
                            drop(rows);
                            let _ = timeout_at(deadline, connection.return_to_pool()).await;
                        })
                    },
                ))
            })
    }

    fn bound_scan<T: Send + 'static>(
        &self,
        stream: SearchStream<T>,
        policy: ScanPolicy,
    ) -> SearchStream<T> {
        bound_scan(
            Arc::clone(&self.scan_gate),
            Arc::clone(&self.scan_wait_gate),
            stream,
            policy,
        )
    }
}
