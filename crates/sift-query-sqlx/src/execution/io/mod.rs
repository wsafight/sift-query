use std::sync::Arc;
use std::time::Duration;

use sift_query_core::{QueryPlan, SearchEntity, SearchOptions};
use sqlx::pool::PoolConnection;
use sqlx::postgres::{PgArguments, PgConnection, PgRow};
use sqlx::{AssertSqlSafe, Connection, Decode, FromRow, Postgres, Row, Type};
use tokio::time::{Instant, timeout_at};

use crate::postgres::bind::build_arguments;
use crate::postgres::decode::{decode_map, decode_summaries};
use crate::{
    PgSearchError, RenderedPgQuery, RowMap, StatementTimeoutMode, SummaryValue, TimeoutStage,
};

pub(crate) struct PreparedPgQuery {
    pub(crate) sql: Arc<str>,
    pub(crate) arguments: PgArguments,
    pub(crate) shape_id: crate::QueryShapeId,
}

impl PreparedPgQuery {
    /// The SQL text marked as safe to execute.
    ///
    /// `sqlx` 0.9 requires dynamic SQL to be wrapped in [`AssertSqlSafe`]. That
    /// assertion holds here because the text is produced by [`PgRenderer`]
    /// from static entity metadata:
    ///
    /// * Identifiers come from `FieldMeta::column` and `EntityMeta::from`,
    ///   which the derive rejects if they contain `;`, `--`, `/*`, or `$`.
    /// * Every user-supplied value becomes a bind parameter, never
    ///   interpolated text.
    /// * Custom operator and aggregate templates are checked for the same
    ///   forbidden tokens when they are declared.
    /// * Partition names are validated as SQL identifiers.
    ///
    /// A [`SqlInterceptor`] may return arbitrary SQL, which is why that trait
    /// is documented as trusted server-side code. Interceptor output reaches
    /// `sqlx` through this same assertion, so an interceptor is responsible for
    /// the safety of whatever it returns.
    ///
    /// [`PgRenderer`]: crate::PgRenderer
    /// [`SqlInterceptor`]: crate::SqlInterceptor
    pub(crate) fn sql(&self) -> AssertSqlSafe<Arc<str>> {
        AssertSqlSafe(Arc::clone(&self.sql))
    }
}

pub(crate) fn prepare(rendered: RenderedPgQuery) -> Result<PreparedPgQuery, PgSearchError> {
    let arguments = build_arguments(&rendered.binds)?;
    Ok(PreparedPgQuery {
        sql: rendered.sql,
        arguments,
        shape_id: rendered.shape_id,
    })
}

pub(crate) async fn fetch_typed<E>(
    connection: PoolConnection<Postgres>,
    prepared: PreparedPgQuery,
    deadline: Instant,
    stage: TimeoutStage,
    mode: StatementTimeoutMode,
) -> Result<(PoolConnection<Postgres>, Vec<E>), PgSearchError>
where
    E: Send + Unpin + for<'row> FromRow<'row, PgRow>,
{
    let connection = configure_statement_timeout_with(mode, connection, deadline, stage).await?;
    let (connection, result) =
        execute_typed_raw::<E>(connection, prepared, deadline, stage).await?;
    finish_statement_with(mode, connection, result, stage).await
}

pub(crate) async fn execute_typed_raw<E>(
    mut connection: PoolConnection<Postgres>,
    prepared: PreparedPgQuery,
    deadline: Instant,
    stage: TimeoutStage,
) -> Result<(PoolConnection<Postgres>, Result<Vec<E>, sqlx::Error>), PgSearchError>
where
    E: Send + Unpin + for<'row> FromRow<'row, PgRow>,
{
    tracing::debug!(
        query_shape_id = prepared.shape_id.0,
        "executing SiftQuery list"
    );
    let started = Instant::now();
    let result = timeout_at(
        deadline,
        sqlx::query_as_with::<Postgres, E, _>(prepared.sql(), prepared.arguments)
            .fetch_all(&mut *connection),
    )
    .await;
    let Ok(result) = result else {
        close_hard(connection).await;
        return Err(PgSearchError::Timeout(stage));
    };
    if let Ok(rows) = &result {
        tracing::debug!(
            list_duration_us = elapsed_micros(started),
            rows_returned = rows.len(),
            "completed SiftQuery list"
        );
    }
    Ok((connection, result))
}

pub(crate) async fn fetch_maps<E: SearchEntity>(
    connection: PoolConnection<Postgres>,
    prepared: PreparedPgQuery,
    plan: &QueryPlan<E>,
    deadline: Instant,
    mode: StatementTimeoutMode,
) -> Result<(PoolConnection<Postgres>, Vec<RowMap>), PgSearchError> {
    let connection =
        configure_statement_timeout_with(mode, connection, deadline, TimeoutStage::ListQuery)
            .await?;
    let (connection, result) = execute_maps_raw(connection, prepared, plan, deadline).await?;
    finish_statement_err_with(mode, connection, result, TimeoutStage::ListQuery).await
}

pub(crate) async fn execute_maps_raw<E: SearchEntity>(
    mut connection: PoolConnection<Postgres>,
    prepared: PreparedPgQuery,
    plan: &QueryPlan<E>,
    deadline: Instant,
) -> Result<(PoolConnection<Postgres>, Result<Vec<RowMap>, PgSearchError>), PgSearchError> {
    tracing::debug!(
        query_shape_id = prepared.shape_id.0,
        "executing SiftQuery map list"
    );
    let started = Instant::now();
    let result = timeout_at(
        deadline,
        sqlx::query_with(prepared.sql(), prepared.arguments).fetch_all(&mut *connection),
    )
    .await;
    let Ok(result) = result else {
        close_hard(connection).await;
        return Err(PgSearchError::Timeout(TimeoutStage::ListQuery));
    };
    let list_duration = elapsed_micros(started);
    let decoded = match result {
        Ok(rows) => {
            let decode_started = Instant::now();
            let decoded = rows
                .iter()
                .map(|row| decode_map(row, plan))
                .collect::<Result<Vec<_>, _>>()
                .map_err(PgSearchError::Decode);
            if let Ok(decoded) = &decoded {
                tracing::debug!(
                    list_duration_us = list_duration,
                    decode_duration_us = elapsed_micros(decode_started),
                    rows_returned = decoded.len(),
                    "completed SiftQuery map list"
                );
            }
            decoded
        }
        Err(error) => Err(external_sql_error(error, TimeoutStage::ListQuery)),
    };
    Ok((connection, decoded))
}

pub(crate) async fn fetch_cluster<E: SearchEntity>(
    connection: PoolConnection<Postgres>,
    prepared: PreparedPgQuery,
    options: Option<&SearchOptions<E>>,
    meta: &'static sift_query_core::EntityMeta,
    deadline: Instant,
    mode: StatementTimeoutMode,
) -> Result<(PoolConnection<Postgres>, (i64, Vec<SummaryValue>)), PgSearchError> {
    let connection =
        configure_statement_timeout_with(mode, connection, deadline, TimeoutStage::ClusterQuery)
            .await?;
    let (connection, result) =
        execute_cluster_raw(connection, prepared, options, meta, deadline).await?;
    finish_statement_err_with(mode, connection, result, TimeoutStage::ClusterQuery).await
}

pub(crate) async fn execute_cluster_raw<E: SearchEntity>(
    mut connection: PoolConnection<Postgres>,
    prepared: PreparedPgQuery,
    options: Option<&SearchOptions<E>>,
    meta: &'static sift_query_core::EntityMeta,
    deadline: Instant,
) -> Result<
    (
        PoolConnection<Postgres>,
        Result<(i64, Vec<SummaryValue>), PgSearchError>,
    ),
    PgSearchError,
> {
    tracing::debug!(
        query_shape_id = prepared.shape_id.0,
        "executing SiftQuery cluster"
    );
    let started = Instant::now();
    let result = timeout_at(
        deadline,
        sqlx::query_with(prepared.sql(), prepared.arguments).fetch_one(&mut *connection),
    )
    .await;
    let Ok(result) = result else {
        close_hard(connection).await;
        return Err(PgSearchError::Timeout(TimeoutStage::ClusterQuery));
    };
    let cluster_duration = elapsed_micros(started);
    let decoded = match result {
        Ok(row) => {
            let decode_started = Instant::now();
            let decoded = row
                .try_get::<i64, _>("sq_count")
                .map_err(PgSearchError::Sql)
                .and_then(|total_count| {
                    decode_summaries(&row, options, meta).map(|summaries| (total_count, summaries))
                });
            if decoded.is_ok() {
                tracing::debug!(
                    cluster_duration_us = cluster_duration,
                    decode_duration_us = elapsed_micros(decode_started),
                    "completed SiftQuery cluster"
                );
            }
            decoded
        }
        Err(error) => Err(external_sql_error(error, TimeoutStage::ClusterQuery)),
    };
    Ok((connection, decoded))
}

pub(crate) async fn fetch_sum<T>(
    connection: PoolConnection<Postgres>,
    prepared: PreparedPgQuery,
    deadline: Instant,
    mode: StatementTimeoutMode,
) -> Result<(PoolConnection<Postgres>, Option<T>), PgSearchError>
where
    T: Send + Unpin + for<'row> Decode<'row, Postgres> + Type<Postgres>,
{
    let mut connection =
        configure_statement_timeout_with(mode, connection, deadline, TimeoutStage::ClusterQuery)
            .await?;
    let started = Instant::now();
    let result = timeout_at(
        deadline,
        sqlx::query_scalar_with::<Postgres, Option<T>, _>(prepared.sql(), prepared.arguments)
            .fetch_one(&mut *connection),
    )
    .await;
    let Ok(result) = result else {
        close_hard(connection).await;
        return Err(PgSearchError::Timeout(TimeoutStage::ClusterQuery));
    };
    let result = finish_statement_with(mode, connection, result, TimeoutStage::ClusterQuery).await;
    tracing::debug!(
        cluster_duration_us = elapsed_micros(started),
        "completed SiftQuery sum"
    );
    result
}

/// Executes a list query on a caller-owned PostgreSQL connection. The
/// connection is deliberately borrowed and is never committed, rolled back,
/// or returned to a pool by this crate.
pub(crate) async fn fetch_typed_external<E>(
    connection: &mut PgConnection,
    prepared: PreparedPgQuery,
    deadline: Instant,
    stage: TimeoutStage,
) -> Result<Vec<E>, PgSearchError>
where
    E: Send + Unpin + for<'row> FromRow<'row, PgRow>,
{
    let result = timeout_at(
        deadline,
        sqlx::query_as_with::<Postgres, E, _>(prepared.sql(), prepared.arguments)
            .fetch_all(&mut *connection),
    )
    .await;
    match result {
        Ok(Ok(rows)) => Ok(rows),
        Ok(Err(error)) => Err(external_sql_error(error, stage)),
        Err(_) => Err(PgSearchError::Timeout(stage)),
    }
}

pub(crate) async fn fetch_maps_external<E: SearchEntity>(
    connection: &mut PgConnection,
    prepared: PreparedPgQuery,
    plan: &QueryPlan<E>,
    deadline: Instant,
) -> Result<Vec<RowMap>, PgSearchError> {
    let result = timeout_at(
        deadline,
        sqlx::query_with(prepared.sql(), prepared.arguments).fetch_all(&mut *connection),
    )
    .await;
    let rows = match result {
        Ok(Ok(rows)) => rows,
        Ok(Err(error)) => return Err(external_sql_error(error, TimeoutStage::ListQuery)),
        Err(_) => return Err(PgSearchError::Timeout(TimeoutStage::ListQuery)),
    };
    rows.iter()
        .map(|row| decode_map(row, plan))
        .collect::<Result<Vec<_>, _>>()
        .map_err(PgSearchError::Decode)
}

pub(crate) async fn fetch_cluster_external<E: SearchEntity>(
    connection: &mut PgConnection,
    prepared: PreparedPgQuery,
    options: Option<&SearchOptions<E>>,
    meta: &'static sift_query_core::EntityMeta,
    deadline: Instant,
) -> Result<(i64, Vec<SummaryValue>), PgSearchError> {
    let result = timeout_at(
        deadline,
        sqlx::query_with(prepared.sql(), prepared.arguments).fetch_one(&mut *connection),
    )
    .await;
    let row = match result {
        Ok(Ok(row)) => row,
        Ok(Err(error)) => return Err(external_sql_error(error, TimeoutStage::ClusterQuery)),
        Err(_) => return Err(PgSearchError::Timeout(TimeoutStage::ClusterQuery)),
    };
    let total_count = row.try_get::<i64, _>("sq_count")?;
    let summaries = decode_summaries(&row, options, meta)?;
    Ok((total_count, summaries))
}

pub(crate) async fn configure_statement_timeout(
    connection: PoolConnection<Postgres>,
    deadline: Instant,
    stage: TimeoutStage,
) -> Result<PoolConnection<Postgres>, PgSearchError> {
    configure_statement_timeout_with(StatementTimeoutMode::PerQuery, connection, deadline, stage)
        .await
}

pub(crate) async fn configure_statement_timeout_with(
    mode: StatementTimeoutMode,
    connection: PoolConnection<Postgres>,
    deadline: Instant,
    stage: TimeoutStage,
) -> Result<PoolConnection<Postgres>, PgSearchError> {
    set_statement_timeout(mode, connection, deadline, stage, false).await
}

pub(crate) async fn configure_local_statement_timeout_with(
    mode: StatementTimeoutMode,
    connection: PoolConnection<Postgres>,
    deadline: Instant,
    stage: TimeoutStage,
) -> Result<PoolConnection<Postgres>, PgSearchError> {
    set_statement_timeout(mode, connection, deadline, stage, true).await
}

async fn set_statement_timeout(
    mode: StatementTimeoutMode,
    mut connection: PoolConnection<Postgres>,
    deadline: Instant,
    stage: TimeoutStage,
    is_local: bool,
) -> Result<PoolConnection<Postgres>, PgSearchError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(PgSearchError::Timeout(stage));
    }
    if mode == StatementTimeoutMode::PoolDefault {
        return Ok(connection);
    }
    let milliseconds = remaining.as_millis().saturating_sub(10).max(1);
    let milliseconds = u64::try_from(milliseconds).unwrap_or(u64::MAX);
    let result = timeout_at(
        deadline,
        sqlx::query_scalar::<_, String>("SELECT set_config('statement_timeout', $1, $2)")
            .bind(milliseconds.to_string())
            .bind(is_local)
            .fetch_one(&mut *connection),
    )
    .await;
    let Ok(result) = result else {
        close_hard(connection).await;
        return Err(PgSearchError::Timeout(stage));
    };
    result.map_err(PgSearchError::Sql)?;
    Ok(connection)
}

pub(crate) async fn finish_statement<T>(
    connection: PoolConnection<Postgres>,
    result: Result<T, sqlx::Error>,
    stage: TimeoutStage,
) -> Result<(PoolConnection<Postgres>, T), PgSearchError> {
    finish_statement_with(StatementTimeoutMode::PerQuery, connection, result, stage).await
}

pub(crate) async fn finish_statement_with<T>(
    mode: StatementTimeoutMode,
    connection: PoolConnection<Postgres>,
    result: Result<T, sqlx::Error>,
    stage: TimeoutStage,
) -> Result<(PoolConnection<Postgres>, T), PgSearchError> {
    finish_statement_err_with(
        mode,
        connection,
        result.map_err(|error| external_sql_error(error, stage)),
        stage,
    )
    .await
}

pub(crate) async fn finish_statement_err_with<T>(
    mode: StatementTimeoutMode,
    mut connection: PoolConnection<Postgres>,
    result: Result<T, PgSearchError>,
    stage: TimeoutStage,
) -> Result<(PoolConnection<Postgres>, T), PgSearchError> {
    if mode == StatementTimeoutMode::PoolDefault {
        return result.map(|value| (connection, value));
    }
    // Restore the session default statement_timeout before returning the
    // connection to the pool. If the reset itself fails or times out (for
    // example inside an aborted Snapshot transaction), close the connection
    // rather than returning it with a live timeout, while preserving any
    // original query error.
    let reset = tokio::time::timeout(
        Duration::from_secs(1),
        sqlx::query("RESET statement_timeout").execute(&mut *connection),
    )
    .await;
    let reset_error = match reset {
        Ok(Ok(_)) => None,
        Ok(Err(error)) => Some(PgSearchError::Sql(error)),
        Err(_) => Some(PgSearchError::Timeout(stage)),
    };
    match result {
        Ok(value) => {
            if let Some(error) = reset_error {
                close_hard(connection).await;
                return Err(error);
            }
            Ok((connection, value))
        }
        Err(error) => {
            if reset_error.is_some() {
                close_hard(connection).await;
            }
            Err(error)
        }
    }
}

pub(crate) async fn fail_statement(
    connection: PoolConnection<Postgres>,
    error: sqlx::Error,
    stage: TimeoutStage,
) -> PgSearchError {
    fail_statement_with(StatementTimeoutMode::PerQuery, connection, error, stage).await
}

pub(crate) async fn fail_statement_with(
    mode: StatementTimeoutMode,
    connection: PoolConnection<Postgres>,
    error: sqlx::Error,
    stage: TimeoutStage,
) -> PgSearchError {
    fail_statement_err_with(mode, connection, external_sql_error(error, stage), stage).await
}

pub(crate) async fn fail_statement_err_with(
    mode: StatementTimeoutMode,
    connection: PoolConnection<Postgres>,
    error: PgSearchError,
    stage: TimeoutStage,
) -> PgSearchError {
    match finish_statement_err_with::<()>(mode, connection, Err(error), stage).await {
        Ok(_) => PgSearchError::Timeout(stage),
        Err(error) => error,
    }
}

pub(crate) async fn fail_statement_err(
    connection: PoolConnection<Postgres>,
    error: PgSearchError,
    stage: TimeoutStage,
) -> PgSearchError {
    fail_statement_err_with(StatementTimeoutMode::PerQuery, connection, error, stage).await
}

pub(crate) fn map_sql_error(error: sqlx::Error, stage: TimeoutStage) -> PgSearchError {
    external_sql_error(error, stage)
}

fn is_statement_timeout(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .is_some_and(|code| code == "57014")
}

fn external_sql_error(error: sqlx::Error, stage: TimeoutStage) -> PgSearchError {
    if is_statement_timeout(&error) {
        PgSearchError::Timeout(stage)
    } else {
        PgSearchError::Sql(error)
    }
}

pub(crate) async fn close_hard(connection: PoolConnection<Postgres>) {
    if connection.detach().close_hard().await.is_err() {
        tracing::warn!(
            error_category = "connection_close",
            "failed to close timed-out PostgreSQL connection"
        );
    }
}

fn elapsed_micros(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}
#[cfg(test)]
mod tests;
