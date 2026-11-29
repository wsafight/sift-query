//! Cancellation and output-failure matrix for MySQL and MariaDB.
//!
//! Every test here runs against both CI services (MySQL 8.4 and MariaDB 11.4)
//! through the same portable executor. The matrix covers:
//!
//! - list/cluster query timeouts, scan and export budget deadlines, and pool
//!   survival after each cancellation path;
//! - mid-stream consumer cancellation releasing the connection;
//! - output failures: typed decode mismatches, decimal summary mismatches,
//!   and missing-table SQL errors without poisoning the pool.
extern crate sift_query_core as sift_query;

use futures_util::TryStreamExt;
use sift_query_core::{QueryPolicy, RawParams, RowValue, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_mysql::{
    CsvExporter, CsvExportPolicy, MySqlExecutionPolicy, MySqlSiftQuery, ScanPolicy, SearchError,
    TimeoutStage,
};
use sqlx::FromRow;
use sqlx::mysql::MySqlPoolOptions;
use std::sync::OnceLock;

static DATABASE_TEST_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

async fn database_test_guard() -> tokio::sync::MutexGuard<'static, ()> {
    DATABASE_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::const_new(()))
        .lock()
        .await
}

/// Rows evaluate `SLEEP` per row through the where clause, so both the list
/// and count queries outlive even generous deadlines.
#[allow(dead_code)]
#[derive(Debug, FromRow, SearchEntity)]
#[search_entity(
    from = "fault_users",
    base_where = "id + SLEEP(0.2) >= 0",
    default_order = "id:asc",
    stable_order = "id:asc",
    timeout_ms = 150
)]
struct SlowUser {
    #[search_field(column = "id", sortable)]
    id: i64,
}

#[allow(dead_code)]
#[derive(Debug, FromRow, SearchEntity)]
#[search_entity(from = "fault_users", default_order = "id:asc", stable_order = "id:asc")]
struct FaultUser {
    #[search_field(column = "id", sortable)]
    id: i64,
    #[search_field(column = "name", operators = [Eq])]
    name: String,
}

/// `name` is declared as `String` while the column is BIGINT, forcing a typed
/// decode mismatch.
#[allow(dead_code)]
#[derive(Debug, FromRow, SearchEntity)]
#[search_entity(from = "fault_types", default_order = "id:asc", stable_order = "id:asc")]
struct TypedMismatch {
    #[search_field(column = "id", sortable)]
    id: i64,
    #[search_field(column = "price")]
    name: String,
}

/// `price` is a DECIMAL(10,2) column; summing it into an integer summary must
/// reject the fractional part.
#[allow(dead_code)]
#[derive(Debug, FromRow, SearchEntity)]
#[search_entity(
    from = "fault_decimal",
    default_order = "id:asc",
    stable_order = "id:asc"
)]
struct DecimalRow {
    #[search_field(column = "id", sortable)]
    id: i64,
    #[search_field(column = "price")]
    price: i64,
}

#[derive(Debug, FromRow, SearchEntity)]
#[search_entity(
    from = "fault_missing_table",
    default_order = "id:asc",
    stable_order = "id:asc"
)]
struct MissingTable {
    #[search_field(column = "id", sortable)]
    id: i64,
}

async fn pool(max_connections: u32) -> sqlx::MySqlPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    MySqlPoolOptions::new()
        .max_connections(max_connections)
        .connect(&url)
        .await
        .unwrap()
}

async fn create_fault_users(pool: &sqlx::MySqlPool) {
    sqlx::query("DROP TABLE IF EXISTS fault_users")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE fault_users (id BIGINT NOT NULL, name VARCHAR(255) NOT NULL)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO fault_users (id, name) VALUES (1, 'a'), (2, 'b'), (3, 'c')")
        .execute(pool)
        .await
        .unwrap();
}

async fn drop_fault_users(pool: &sqlx::MySqlPool) {
    sqlx::query("DROP TABLE IF EXISTS fault_users")
        .execute(pool)
        .await
        .unwrap();
}

async fn assert_pool_usable(pool: &sqlx::MySqlPool) {
    let value: i32 = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        sqlx::query_scalar("SELECT 1").fetch_one(pool),
    )
    .await
    .expect("pool must answer within 2s after a cancelled query")
    .unwrap();
    assert_eq!(value, 1);
}

fn slow_search(pool: sqlx::MySqlPool) -> MySqlSiftQuery {
    MySqlSiftQuery::new(pool).with_policy(
        QueryPolicy::default(),
        MySqlExecutionPolicy {
            timeout: std::time::Duration::from_millis(150),
        },
    )
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_list_timeout_reports_list_stage_and_pool_survives() {
    let _guard = database_test_guard().await;
    let pool = pool(1).await;
    create_fault_users(&pool).await;

    let search = slow_search(pool.clone());
    let query = search.parse::<SlowUser>(&RawParams::parse("").unwrap()).unwrap();
    let error = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap_err();
    assert!(
        matches!(error, SearchError::Timeout(TimeoutStage::ListQuery)),
        "{error:?}"
    );
    assert_pool_usable(&pool).await;
    drop_fault_users(&pool).await;
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_count_timeout_reports_cluster_stage() {
    let _guard = database_test_guard().await;
    let pool = pool(1).await;
    create_fault_users(&pool).await;

    // `count` only runs the cluster query, so a slow entity deterministically
    // covers the cluster-timeout stage without racing the list query.
    let search = slow_search(pool.clone());
    let query = search.parse::<SlowUser>(&RawParams::parse("").unwrap()).unwrap();
    let error = search
        .count(&query, &ServerScope::unrestricted())
        .await
        .unwrap_err();
    assert!(
        matches!(error, SearchError::Timeout(TimeoutStage::ClusterQuery)),
        "{error:?}"
    );
    assert_pool_usable(&pool).await;
    drop_fault_users(&pool).await;
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_scan_budget_timeout_reports_scan_stage() {
    let _guard = database_test_guard().await;
    let pool = pool(2).await;
    create_fault_users(&pool).await;

    let search = MySqlSiftQuery::new(pool.clone());
    let query = search.parse::<SlowUser>(&RawParams::parse("").unwrap()).unwrap();
    let error = search
        .scan(
            &query,
            &ServerScope::unrestricted(),
            ScanPolicy {
                max_rows: 100,
                timeout: std::time::Duration::from_millis(150),
                ..ScanPolicy::default()
            },
        )
        .unwrap()
        .await
        .unwrap_err();
    assert!(
        matches!(error, SearchError::Timeout(TimeoutStage::Scan)),
        "{error:?}"
    );
    assert_pool_usable(&pool).await;
    drop_fault_users(&pool).await;
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_dropping_a_scan_stream_mid_flight_releases_the_connection() {
    let _guard = database_test_guard().await;
    let pool = pool(1).await;
    create_fault_users(&pool).await;

    let search = MySqlSiftQuery::new(pool.clone());
    let query = search
        .parse::<FaultUser>(&RawParams::parse("").unwrap())
        .unwrap();
    let mut stream = search
        .scan_stream(
            &query,
            &ServerScope::unrestricted(),
            ScanPolicy {
                max_rows: 100,
                ..ScanPolicy::default()
            },
        )
        .unwrap();
    // Consume one row, then drop the stream while rows remain unread.
    let first = stream.try_next().await.unwrap();
    assert!(first.is_some());
    drop(stream);

    assert_pool_usable(&pool).await;
    drop_fault_users(&pool).await;
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_export_timeout_surfaces_as_a_timeout_and_pool_survives() {
    let _guard = database_test_guard().await;
    let pool = pool(2).await;
    create_fault_users(&pool).await;

    let search = MySqlSiftQuery::new(pool.clone());
    let query = search.parse::<SlowUser>(&RawParams::parse("").unwrap()).unwrap();
    let mut output = Vec::new();
    let error = CsvExporter::new(CsvExportPolicy {
        max_rows: 100,
        timeout: std::time::Duration::from_millis(150),
        ..CsvExportPolicy::default()
    })
    .export::<SlowUser, _>(&search, &query, &ServerScope::unrestricted(), &mut output)
    .await
    .unwrap_err();
    assert!(
        matches!(
            error,
            SearchError::Timeout(TimeoutStage::Scan | TimeoutStage::Export)
        ),
        "{error:?}"
    );
    assert_pool_usable(&pool).await;
    drop_fault_users(&pool).await;
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_typed_decode_mismatch_is_a_sql_error_not_a_panic() {
    let _guard = database_test_guard().await;
    let pool = pool(1).await;
    sqlx::query("DROP TABLE IF EXISTS fault_types")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE fault_types (id BIGINT NOT NULL, price BIGINT NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO fault_types (id, price) VALUES (1, 12)")
        .execute(&pool)
        .await
        .unwrap();

    let search = MySqlSiftQuery::new(pool.clone());
    let query = search
        .parse::<TypedMismatch>(&RawParams::parse("").unwrap())
        .unwrap();
    let error = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap_err();
    assert!(
        matches!(error, SearchError::Sql(_) | SearchError::Decode { .. }),
        "{error:?}"
    );
    assert_pool_usable(&pool).await;
    sqlx::query("DROP TABLE IF EXISTS fault_types")
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_fractional_decimal_sum_into_integer_is_rejected() {
    let _guard = database_test_guard().await;
    let pool = pool(1).await;
    sqlx::query("DROP TABLE IF EXISTS fault_decimal")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE fault_decimal (id BIGINT NOT NULL, price DECIMAL(10,2) NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO fault_decimal (id, price) VALUES (1, 12.50)")
        .execute(&pool)
        .await
        .unwrap();

    let search = MySqlSiftQuery::new(pool.clone());
    let error = search
        .sum::<DecimalRow, i64, _>(
            &search
                .parse::<DecimalRow>(&RawParams::parse("").unwrap())
                .unwrap(),
            &ServerScope::unrestricted(),
            DecimalRowFields::PRICE,
        )
        .await
        .unwrap_err();
    let SearchError::Decode { column, reason } = error else {
        panic!("expected a decode rejection, got {error:?}");
    };
    assert_eq!(column, "sq_sum");
    assert!(
        reason.contains("fractional"),
        "unexpected reason: {reason}"
    );
    assert_pool_usable(&pool).await;
    sqlx::query("DROP TABLE IF EXISTS fault_decimal")
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_whole_decimal_sum_into_integer_is_accepted() {
    let _guard = database_test_guard().await;
    let pool = pool(1).await;
    sqlx::query("DROP TABLE IF EXISTS fault_decimal")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE fault_decimal (id BIGINT NOT NULL, price DECIMAL(10,2) NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO fault_decimal (id, price) VALUES (1, 12.00), (2, 3.00)")
        .execute(&pool)
        .await
        .unwrap();

    let search = MySqlSiftQuery::new(pool.clone());
    let total = search
        .sum::<DecimalRow, i64, _>(
            &search
                .parse::<DecimalRow>(&RawParams::parse("").unwrap())
                .unwrap(),
            &ServerScope::unrestricted(),
            DecimalRowFields::PRICE,
        )
        .await
        .unwrap();
    assert_eq!(total, Some(RowValue::I64(15)));
    sqlx::query("DROP TABLE IF EXISTS fault_decimal")
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_missing_table_is_a_sql_error_and_pool_survives() {
    let _guard = database_test_guard().await;
    let pool = pool(1).await;
    sqlx::query("DROP TABLE IF EXISTS fault_missing_table")
        .execute(&pool)
        .await
        .unwrap();

    let search = MySqlSiftQuery::new(pool.clone());
    let query = search
        .parse::<MissingTable>(&RawParams::parse("").unwrap())
        .unwrap();
    let error = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap_err();
    assert!(matches!(error, SearchError::Sql(_)), "{error:?}");
    assert_pool_usable(&pool).await;
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_concurrent_timeout_does_not_block_sibling_connections() {
    let _guard = database_test_guard().await;
    let pool = pool(2).await;
    create_fault_users(&pool).await;

    let search = slow_search(pool.clone());
    let query = search.parse::<SlowUser>(&RawParams::parse("").unwrap()).unwrap();
    let scope = ServerScope::unrestricted();
    let slow = async {
        search.search(&query, &scope).await.unwrap_err()
    };
    let fast = async {
        let rows = search
            .scan(
                &search
                    .parse::<FaultUser>(&RawParams::parse("").unwrap())
                    .unwrap(),
                &ServerScope::unrestricted(),
                ScanPolicy::default(),
            )
            .unwrap()
            .await
            .unwrap();
        rows.len()
    };
    let (error, fast_rows) = tokio::join!(slow, fast);
    assert!(
        matches!(error, SearchError::Timeout(TimeoutStage::ListQuery)),
        "{error:?}"
    );
    assert_eq!(fast_rows, 3);
    drop_fault_users(&pool).await;
}

#[tokio::test]
#[ignore = "requires DATABASE_URL pointing to a MySQL or MariaDB test service"]
async fn mysql_map_decode_mismatch_is_isolated_per_row_decode() {
    let _guard = database_test_guard().await;
    let pool = pool(1).await;
    sqlx::query("DROP TABLE IF EXISTS fault_types")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE fault_types (id BIGINT NOT NULL, price BIGINT NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO fault_types (id, price) VALUES (1, 12)")
        .execute(&pool)
        .await
        .unwrap();

    // The map target decodes `price` as the declared String type; a BIGINT
    // column must surface as a decode failure instead of silent coercion.
    let search = MySqlSiftQuery::new(pool.clone());
    let query = search
        .parse::<TypedMismatch>(&RawParams::parse("").unwrap())
        .unwrap();
    let error = search
        .search_map(&query, &ServerScope::unrestricted())
        .await
        .unwrap_err();
    assert!(
        matches!(error, SearchError::Decode { .. } | SearchError::Sql(_)),
        "{error:?}"
    );
    assert_pool_usable(&pool).await;
    sqlx::query("DROP TABLE IF EXISTS fault_types")
        .execute(&pool)
        .await
        .unwrap();
}
