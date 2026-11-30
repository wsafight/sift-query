use std::future::Future;

use sift_query_core::{QueryPlan, SearchEntity, SearchOptions};
use sqlx::FromRow;
use sqlx::Postgres;
use sqlx::pool::PoolConnection;
use sqlx::postgres::PgRow;
use tokio::time::{Instant, timeout_at};

use crate::execution::io::{
    PreparedPgQuery, close_hard, configure_local_statement_timeout_with,
    configure_statement_timeout_with, execute_cluster_raw, execute_maps_raw, execute_typed_raw,
    fail_statement_err_with, fetch_cluster, finish_statement_err_with, map_sql_error,
};
use crate::{Page, PgSearchError, PgSiftQuery, RowMap, TimeoutStage};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecutionStrategy {
    #[default]
    SequentialBestEffort,
    ParallelBestEffort,
    Snapshot(SnapshotIsolation),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnapshotIsolation {
    #[default]
    RepeatableRead,
    Serializable,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CountStrategy {
    #[default]
    Separate,
    WindowWhenPossible,
    /// Uses PostgreSQL `EXPLAIN (FORMAT JSON)` planner row estimates instead of
    /// executing `COUNT(*)` (inspired by `PostgREST` `Prefer: count=planned`).
    /// Falls back to exact `Separate` when summaries are requested or inside a
    /// snapshot transaction.
    Planned,
    /// Runs `EXPLAIN (FORMAT JSON)` first; if the estimated row count is at or
    /// below `threshold`, executes an exact `COUNT(*)`, otherwise returns the
    /// planner estimate (inspired by `PostgREST` `Prefer: count=estimated`).
    Estimated {
        threshold: u64,
    },
}

/// Controls whether PostgreSQL `statement_timeout` is set and reset on every
/// query or delegated to the connection pool's session default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum StatementTimeoutMode {
    /// Applies `set_config('statement_timeout', ...)` before each query and
    /// `RESET statement_timeout` before returning the connection to the pool.
    #[default]
    PerQuery,
    /// Skips per-query `set_config` and `RESET statement_timeout`, relying on
    /// pool-level `statement_timeout` plus the client-side deadline (which
    /// hard-closes the connection on timeout). Saves 2 round-trips per query.
    PoolDefault,
}

impl PgSiftQuery {
    pub(crate) async fn execute_typed_pair<E, R>(
        &self,
        list: Option<PreparedPgQuery>,
        cluster: PreparedPgQuery,
        options: Option<&SearchOptions<E>>,
        deadline: Instant,
    ) -> Result<Page<R>, PgSearchError>
    where
        E: SearchEntity,
        R: Send + Unpin + for<'row> FromRow<'row, PgRow>,
    {
        self.execute_pair(
            list,
            cluster,
            options,
            deadline,
            |connection, rendered, deadline| async move {
                let (connection, result) =
                    execute_typed_raw::<R>(connection, rendered, deadline, TimeoutStage::ListQuery)
                        .await?;
                Ok((
                    connection,
                    result.map_err(|error| map_sql_error(error, TimeoutStage::ListQuery)),
                ))
            },
        )
        .await
    }

    pub(crate) async fn execute_map_pair<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        list: Option<PreparedPgQuery>,
        cluster: PreparedPgQuery,
        options: Option<&SearchOptions<E>>,
        deadline: Instant,
    ) -> Result<Page<RowMap>, PgSearchError> {
        self.execute_pair(
            list,
            cluster,
            options,
            deadline,
            |connection, rendered, deadline| async move {
                execute_maps_raw(connection, rendered, plan, deadline).await
            },
        )
        .await
    }

    async fn execute_pair<E, T, F, Fut>(
        &self,
        list: Option<PreparedPgQuery>,
        cluster: PreparedPgQuery,
        options: Option<&SearchOptions<E>>,
        deadline: Instant,
        execute_list: F,
    ) -> Result<Page<T>, PgSearchError>
    where
        E: SearchEntity,
        F: FnOnce(PoolConnection<Postgres>, PreparedPgQuery, Instant) -> Fut,
        Fut: Future<
            Output = Result<
                (PoolConnection<Postgres>, Result<Vec<T>, PgSearchError>),
                PgSearchError,
            >,
        >,
    {
        let strategy = match self.execution.strategy {
            ExecutionStrategy::ParallelBestEffort
                if self.pool.options().get_max_connections() < 2 =>
            {
                ExecutionStrategy::SequentialBestEffort
            }
            other => other,
        };
        let mode = self.execution.statement_timeout_mode;
        match strategy {
            ExecutionStrategy::SequentialBestEffort => {
                let connection = self.acquire(deadline).await?;
                let connection = configure_statement_timeout_with(
                    mode,
                    connection,
                    deadline,
                    TimeoutStage::ListQuery,
                )
                .await?;
                let (connection, data) = match list {
                    Some(rendered) => {
                        let (connection, result) =
                            execute_list(connection, rendered, deadline).await?;
                        match result {
                            Ok(rows) => (connection, rows),
                            Err(error) => {
                                return Err(fail_statement_err_with(
                                    mode,
                                    connection,
                                    error,
                                    TimeoutStage::ListQuery,
                                )
                                .await);
                            }
                        }
                    }
                    None => (connection, Vec::new()),
                };
                let (connection, cluster_result) =
                    execute_cluster_raw(connection, cluster, options, E::META, deadline).await?;
                let (_, (total_count, summaries)) = finish_statement_err_with(
                    mode,
                    connection,
                    cluster_result,
                    TimeoutStage::ClusterQuery,
                )
                .await?;
                Ok(Page::new(data, total_count, summaries, None))
            }
            ExecutionStrategy::ParallelBestEffort => {
                let Some(list) = list else {
                    let connection = self.acquire(deadline).await?;
                    let (_, (total_count, summaries)) =
                        fetch_cluster(connection, cluster, options, E::META, deadline, mode)
                            .await?;
                    return Ok(Page::new(Vec::new(), total_count, summaries, None));
                };
                let permit = timeout_at(deadline, self.parallel_gate.acquire())
                    .await
                    .map_err(|_| PgSearchError::Timeout(TimeoutStage::PoolAcquire))?
                    .map_err(|_| PgSearchError::ParallelGateClosed)?;
                let list_future = async {
                    let mut connection = self.acquire(deadline).await?;
                    // If the sibling branch fails first, try_join cancels this
                    // future; closing on drop prevents returning a connection
                    // with a live statement_timeout or in-flight query.
                    connection.close_on_drop();
                    let connection = configure_statement_timeout_with(
                        mode,
                        connection,
                        deadline,
                        TimeoutStage::ListQuery,
                    )
                    .await?;
                    let (connection, result) = execute_list(connection, list, deadline).await?;
                    let (mut connection, rows) = finish_statement_err_with(
                        mode,
                        connection,
                        result,
                        TimeoutStage::ListQuery,
                    )
                    .await?;
                    connection.return_to_pool().await;
                    Ok::<_, PgSearchError>(rows)
                };
                let cluster_future = async {
                    let mut connection = self.acquire(deadline).await?;
                    connection.close_on_drop();
                    let (mut connection, cluster) =
                        fetch_cluster(connection, cluster, options, E::META, deadline, mode)
                            .await?;
                    connection.return_to_pool().await;
                    Ok::<_, PgSearchError>(cluster)
                };
                let result = futures_util::future::try_join(list_future, cluster_future).await;
                drop(permit);
                let (data, (total_count, summaries)) = result?;
                Ok(Page::new(data, total_count, summaries, None))
            }
            ExecutionStrategy::Snapshot(isolation) => {
                let mut connection = self.acquire(deadline).await?;
                connection.close_on_drop();
                let connection = begin_snapshot(connection, isolation, deadline).await?;
                let connection = configure_local_statement_timeout_with(
                    mode,
                    connection,
                    deadline,
                    TimeoutStage::ListQuery,
                )
                .await?;
                let (connection, data) = match list {
                    Some(rendered) => {
                        let (connection, result) =
                            execute_list(connection, rendered, deadline).await?;
                        (connection, result?)
                    }
                    None => (connection, Vec::new()),
                };
                let (connection, cluster_result) =
                    execute_cluster_raw(connection, cluster, options, E::META, deadline).await?;
                let (total_count, summaries) = cluster_result?;
                let mut connection = commit(connection, deadline).await?;
                connection.return_to_pool().await;
                Ok(Page::new(data, total_count, summaries, None))
            }
        }
    }
}

async fn begin_snapshot(
    connection: PoolConnection<Postgres>,
    isolation: SnapshotIsolation,
    deadline: Instant,
) -> Result<PoolConnection<Postgres>, PgSearchError> {
    let sql = match isolation {
        SnapshotIsolation::RepeatableRead => "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
        SnapshotIsolation::Serializable => "BEGIN ISOLATION LEVEL SERIALIZABLE READ ONLY",
    };
    execute_control(connection, sql, deadline).await
}

async fn commit(
    connection: PoolConnection<Postgres>,
    deadline: Instant,
) -> Result<PoolConnection<Postgres>, PgSearchError> {
    execute_control(connection, "COMMIT", deadline).await
}

async fn execute_control(
    mut connection: PoolConnection<Postgres>,
    sql: &'static str,
    deadline: Instant,
) -> Result<PoolConnection<Postgres>, PgSearchError> {
    let result = timeout_at(deadline, sqlx::query(sql).execute(&mut *connection)).await;
    let Ok(result) = result else {
        close_hard(connection).await;
        return Err(PgSearchError::Timeout(TimeoutStage::ClusterQuery));
    };
    match result {
        Ok(_) => Ok(connection),
        Err(error) => {
            close_hard(connection).await;
            Err(PgSearchError::Sql(error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL instance in DATABASE_URL"]
    async fn snapshot_control_faults_discard_connection_and_release_pool_slot() {
        let url = std::env::var("DATABASE_URL").unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .unwrap();
        let admin = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .unwrap();
        for control in ["COMMIT", "ROLLBACK"] {
            let mut connection = pool.acquire().await.unwrap();
            connection.close_on_drop();
            let mut connection = begin_snapshot(
                connection,
                SnapshotIsolation::RepeatableRead,
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
            let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *connection)
                .await
                .unwrap();
            // Terminate only the connection acquired by this test.
            assert!(
                sqlx::query_scalar::<_, bool>("SELECT pg_terminate_backend($1)")
                    .bind(pid)
                    .fetch_one(&admin)
                    .await
                    .unwrap()
            );
            assert!(
                execute_control(connection, control, Instant::now() + Duration::from_secs(5))
                    .await
                    .is_err()
            );
            assert_clean(&pool).await;
        }
        let mut connection = pool.acquire().await.unwrap();
        connection.close_on_drop();
        let connection = begin_snapshot(
            connection,
            SnapshotIsolation::Serializable,
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(matches!(
            commit(connection, Instant::now() - Duration::from_secs(1)).await,
            Err(PgSearchError::Timeout(_))
        ));
        assert_clean(&pool).await;
        pool.close().await;
        admin.close().await;
    }

    async fn assert_clean(pool: &sqlx::PgPool) {
        let read_only: String = tokio::time::timeout(
            Duration::from_secs(5),
            sqlx::query_scalar("SHOW transaction_read_only").fetch_one(pool),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(read_only, "off");
    }
}
