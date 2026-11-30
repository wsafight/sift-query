use sift_query_core::{QueryPlan, SearchEntity};
use sqlx::postgres::PgRow;
use sqlx::{FromRow, Postgres, Row};
use tokio::time::{Instant, timeout_at};

use crate::execution::io::{
    PreparedPgQuery, close_hard, configure_statement_timeout_with, execute_cluster_raw,
    fail_statement_err_with, fail_statement_with, finish_statement_err_with, finish_statement_with,
};
use crate::postgres::decode::decode_map;
use crate::{Page, PgSearchError, PgSiftQuery, RowMap, TimeoutStage};

impl PgSiftQuery {
    pub(crate) async fn execute_window_typed<E, R, F>(
        &self,
        window: PreparedPgQuery,
        fallback: F,
        deadline: Instant,
    ) -> Result<Page<R>, PgSearchError>
    where
        E: SearchEntity,
        R: Send + Unpin + for<'row> FromRow<'row, PgRow>,
        F: FnOnce() -> Result<PreparedPgQuery, PgSearchError>,
    {
        self.execute_window_with::<E, R, _, _>(window, fallback, deadline, |row| {
            R::from_row(row).map_err(PgSearchError::Sql)
        })
        .await
    }

    pub(crate) async fn execute_window_map<E: SearchEntity, F>(
        &self,
        plan: &QueryPlan<E>,
        window: PreparedPgQuery,
        fallback: F,
        deadline: Instant,
    ) -> Result<Page<RowMap>, PgSearchError>
    where
        F: FnOnce() -> Result<PreparedPgQuery, PgSearchError>,
    {
        self.execute_window_with::<E, RowMap, _, _>(window, fallback, deadline, |row| {
            decode_map(row, plan).map_err(PgSearchError::Decode)
        })
        .await
    }

    async fn execute_window_with<E, R, D, F>(
        &self,
        window: PreparedPgQuery,
        fallback: F,
        deadline: Instant,
        decode: D,
    ) -> Result<Page<R>, PgSearchError>
    where
        E: SearchEntity,
        D: Fn(&PgRow) -> Result<R, PgSearchError>,
        F: FnOnce() -> Result<PreparedPgQuery, PgSearchError>,
    {
        let mode = self.execution.statement_timeout_mode;
        let connection = self.acquire(deadline).await?;
        let connection =
            configure_statement_timeout_with(mode, connection, deadline, TimeoutStage::ListQuery)
                .await?;
        let (connection, rows) = match fetch_window_rows_raw(connection, window, deadline).await? {
            (connection, Ok(rows)) => (connection, rows),
            (connection, Err(error)) => {
                return Err(
                    fail_statement_with(mode, connection, error, TimeoutStage::ListQuery).await,
                );
            }
        };
        let decoded = rows
            .first()
            .map(|row| row.try_get::<i64, _>("sq_total_count"))
            .transpose()
            .map_err(PgSearchError::Sql)
            .and_then(|total_count| {
                let data = rows.iter().map(decode).collect::<Result<Vec<_>, _>>()?;
                Ok((data, total_count))
            });
        let (data, total_count) = match decoded {
            Ok((data, Some(count))) => {
                finish_statement_with(mode, connection, Ok(()), TimeoutStage::ListQuery).await?;
                (data, count)
            }
            Ok((data, None)) => {
                let fallback = match fallback() {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        return Err(fail_statement_err_with(
                            mode,
                            connection,
                            error,
                            TimeoutStage::ClusterQuery,
                        )
                        .await);
                    }
                };
                let (connection, cluster) =
                    execute_cluster_raw::<E>(connection, fallback, None, E::META, deadline).await?;
                let (_, (count, _)) = finish_statement_err_with(
                    mode,
                    connection,
                    cluster,
                    TimeoutStage::ClusterQuery,
                )
                .await?;
                (data, count)
            }
            Err(error) => {
                return Err(fail_statement_err_with(
                    mode,
                    connection,
                    error,
                    TimeoutStage::ListQuery,
                )
                .await);
            }
        };
        Ok(Page::new(data, total_count, Vec::new(), None))
    }

    pub(crate) async fn execute_planned_typed<E, R, F>(
        &self,
        list: Option<PreparedPgQuery>,
        explain_cluster: PreparedPgQuery,
        exact_fallback: Option<(u64, F)>,
        deadline: Instant,
    ) -> Result<Page<R>, PgSearchError>
    where
        E: SearchEntity,
        R: Send + Unpin + for<'row> FromRow<'row, PgRow>,
        F: FnOnce() -> Result<PreparedPgQuery, PgSearchError>,
    {
        self.execute_planned_with::<E, R, _, _>(
            list,
            explain_cluster,
            exact_fallback,
            deadline,
            |row| R::from_row(row).map_err(PgSearchError::Sql),
        )
        .await
    }

    pub(crate) async fn execute_planned_map<E: SearchEntity, F>(
        &self,
        plan: &QueryPlan<E>,
        list: Option<PreparedPgQuery>,
        explain_cluster: PreparedPgQuery,
        exact_fallback: Option<(u64, F)>,
        deadline: Instant,
    ) -> Result<Page<RowMap>, PgSearchError>
    where
        F: FnOnce() -> Result<PreparedPgQuery, PgSearchError>,
    {
        self.execute_planned_with::<E, RowMap, _, _>(
            list,
            explain_cluster,
            exact_fallback,
            deadline,
            |row| decode_map(row, plan).map_err(PgSearchError::Decode),
        )
        .await
    }

    async fn execute_planned_with<E, R, D, F>(
        &self,
        list: Option<PreparedPgQuery>,
        explain_cluster: PreparedPgQuery,
        exact_fallback: Option<(u64, F)>,
        deadline: Instant,
        decode: D,
    ) -> Result<Page<R>, PgSearchError>
    where
        E: SearchEntity,
        D: Fn(&PgRow) -> Result<R, PgSearchError>,
        F: FnOnce() -> Result<PreparedPgQuery, PgSearchError>,
    {
        let mode = self.execution.statement_timeout_mode;
        let connection = self.acquire(deadline).await?;
        let mut connection =
            configure_statement_timeout_with(mode, connection, deadline, TimeoutStage::ListQuery)
                .await?;
        let data = if let Some(list_query) = list {
            let (conn, rows) = match fetch_window_rows_raw(connection, list_query, deadline).await?
            {
                (conn, Ok(rows)) => (conn, rows),
                (conn, Err(error)) => {
                    return Err(
                        fail_statement_with(mode, conn, error, TimeoutStage::ListQuery).await,
                    );
                }
            };
            connection = conn;
            match rows.iter().map(decode).collect::<Result<Vec<_>, _>>() {
                Ok(data) => data,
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
        } else {
            Vec::new()
        };

        let explain_sql: std::sync::Arc<str> =
            format!("EXPLAIN (FORMAT JSON) {}", explain_cluster.sql).into();
        let explain_res = timeout_at(
            deadline,
            sqlx::query_with(sqlx::AssertSqlSafe(explain_sql), explain_cluster.arguments)
                .fetch_one(&mut *connection),
        )
        .await;
        let Ok(explain_res) = explain_res else {
            close_hard(connection).await;
            return Err(PgSearchError::Timeout(TimeoutStage::ClusterQuery));
        };
        let row = match explain_res {
            Ok(row) => row,
            Err(error) => {
                return Err(fail_statement_with(
                    mode,
                    connection,
                    error,
                    TimeoutStage::ClusterQuery,
                )
                .await);
            }
        };
        let estimated = match row
            .try_get::<sqlx::types::Json<serde_json::Value>, _>(0)
            .map_err(PgSearchError::Sql)
        {
            Ok(json) => extract_planned_rows(&json.0).unwrap_or(0),
            Err(error) => {
                return Err(fail_statement_err_with(
                    mode,
                    connection,
                    error,
                    TimeoutStage::ClusterQuery,
                )
                .await);
            }
        };

        let needs_exact = exact_fallback.as_ref().is_some_and(|(threshold, _)| {
            u64::try_from(estimated).is_ok_and(|est| est <= *threshold)
        });
        let total_count = if needs_exact {
            let (_, build_exact) = exact_fallback.expect("checked above");
            let exact_query = match build_exact() {
                Ok(q) => q,
                Err(error) => {
                    return Err(fail_statement_err_with(
                        mode,
                        connection,
                        error,
                        TimeoutStage::ClusterQuery,
                    )
                    .await);
                }
            };
            let (conn, cluster) =
                execute_cluster_raw::<E>(connection, exact_query, None, E::META, deadline).await?;
            let (_, (count, _)) =
                finish_statement_err_with(mode, conn, cluster, TimeoutStage::ClusterQuery).await?;
            count
        } else {
            finish_statement_with(mode, connection, Ok(()), TimeoutStage::ClusterQuery).await?;
            estimated
        };
        Ok(Page::new(data, total_count, Vec::new(), None))
    }
}

/// Extracts the estimated row count from a PostgreSQL `EXPLAIN (FORMAT JSON)`
/// payload for a `SELECT count(*) FROM ...` cluster query.
pub(crate) fn extract_planned_rows(explain: &serde_json::Value) -> Option<i64> {
    let plan = explain.as_array()?.first()?.get("Plan")?;
    let target = if plan.get("Node Type").and_then(serde_json::Value::as_str) == Some("Aggregate") {
        plan.get("Plans")
            .and_then(serde_json::Value::as_array)
            .and_then(|plans| plans.first())
            .unwrap_or(plan)
    } else {
        plan
    };
    let rows = target.get("Plan Rows")?;
    if let Some(value) = rows.as_i64() {
        Some(value.max(0))
    } else if let Some(value) = rows.as_u64() {
        i64::try_from(value).ok()
    } else {
        #[allow(clippy::cast_possible_truncation)]
        rows.as_f64()
            .filter(|v| v.is_finite())
            .map(|v| (v.round() as i64).max(0))
    }
}

async fn fetch_window_rows_raw(
    mut connection: sqlx::pool::PoolConnection<Postgres>,
    prepared: PreparedPgQuery,
    deadline: Instant,
) -> Result<
    (
        sqlx::pool::PoolConnection<Postgres>,
        Result<Vec<PgRow>, sqlx::Error>,
    ),
    PgSearchError,
> {
    let result = timeout_at(
        deadline,
        sqlx::query_with(prepared.sql(), prepared.arguments).fetch_all(&mut *connection),
    )
    .await;
    let Ok(result) = result else {
        close_hard(connection).await;
        return Err(PgSearchError::Timeout(TimeoutStage::ListQuery));
    };
    Ok((connection, result))
}

#[cfg(test)]
mod planned_tests {
    use super::extract_planned_rows;

    #[test]
    fn extracts_child_plan_rows_under_aggregate() {
        let json = serde_json::json!([
            {
                "Plan": {
                    "Node Type": "Aggregate",
                    "Plan Rows": 1,
                    "Plans": [
                        {
                            "Node Type": "Seq Scan",
                            "Plan Rows": 42500
                        }
                    ]
                }
            }
        ]);
        assert_eq!(extract_planned_rows(&json), Some(42_500));
    }

    #[test]
    fn extracts_root_plan_rows_when_not_aggregate() {
        let json = serde_json::json!([
            {
                "Plan": {
                    "Node Type": "Index Scan",
                    "Plan Rows": 123.6
                }
            }
        ]);
        assert_eq!(extract_planned_rows(&json), Some(124));
    }

    #[test]
    fn handles_malformed_empty_negative_and_zero_plan_rows() {
        assert_eq!(extract_planned_rows(&serde_json::json!([])), None);
        assert_eq!(extract_planned_rows(&serde_json::json!({})), None);
        assert_eq!(extract_planned_rows(&serde_json::json!([{}])), None);
        assert_eq!(
            extract_planned_rows(&serde_json::json!([{ "Plan": { "Node Type": "Seq Scan" } }])),
            None
        );
        assert_eq!(
            extract_planned_rows(&serde_json::json!([{
                "Plan": { "Node Type": "Seq Scan", "Plan Rows": -5 }
            }])),
            Some(0)
        );
        assert_eq!(
            extract_planned_rows(&serde_json::json!([{
                "Plan": { "Node Type": "Seq Scan", "Plan Rows": 0 }
            }])),
            Some(0)
        );
    }
}
