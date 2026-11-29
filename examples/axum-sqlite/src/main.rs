//! Zero-dependency runnable Axum + in-memory SQLite example.
//!
//! Run with: `cargo run -p sift-query-example-axum-sqlite`

use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use sift_query::{
    CsvExportDescriptor, CsvExportPolicy, NdjsonExportDescriptor, NdjsonExportPolicy, Page,
    QueryPolicy, RowMap, SearchEntity, SearchParams, ServerScope, SqliteCsvExporter,
    SqliteNdjsonExporter, SqliteSiftQuery, WebError,
};
use sqlx::FromRow;
use sqlx::sqlite::SqlitePoolOptions;

#[derive(Debug, FromRow, SearchEntity, Serialize)]
#[search_entity(
    from = "app_user u",
    base_where = "u.deleted = 0",
    default_order = "id:asc",
    stable_order = "id:asc"
)]
struct User {
    #[search_field(column = "u.id", sortable, operators = [Eq, InList])]
    id: i64,
    #[search_field(column = "u.username", sortable, operators = [Eq, StartWith, Contain])]
    username: String,
    #[search_field(column = "u.status", sortable, operators = [Eq, InList])]
    status: i32,
}

async fn list_users(
    State(search): State<SqliteSiftQuery>,
    query: SearchParams,
) -> Result<Json<Page<User>>, WebError> {
    let scope = ServerScope::<User>::unrestricted();
    let page = search.search::<User>(query.raw(), &scope).await?;
    Ok(Json(page))
}

async fn list_users_map(
    State(search): State<SqliteSiftQuery>,
    query: SearchParams,
) -> Result<Json<Page<RowMap>>, WebError> {
    let scope = ServerScope::<User>::unrestricted();
    let page = search.search_map::<User>(query.raw(), &scope).await?;
    Ok(Json(page))
}

async fn export_csv(
    State(search): State<SqliteSiftQuery>,
    query: SearchParams,
) -> Result<impl IntoResponse, WebError> {
    let scope = ServerScope::<User>::unrestricted();
    let descriptor = CsvExportDescriptor::new("users.csv").expect("valid static filename");
    let mut bytes = Vec::new();
    SqliteCsvExporter::new(CsvExportPolicy::default())
        .export::<User, _>(&search, query.raw(), &scope, &mut bytes)
        .await?;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(descriptor.content_type),
    );
    if let Ok(value) = HeaderValue::from_str(&descriptor.content_disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok((headers, bytes))
}

async fn export_ndjson(
    State(search): State<SqliteSiftQuery>,
    query: SearchParams,
) -> Result<impl IntoResponse, WebError> {
    let scope = ServerScope::<User>::unrestricted();
    let descriptor = NdjsonExportDescriptor::new("users.ndjson").expect("valid static filename");
    let mut bytes = Vec::new();
    SqliteNdjsonExporter::new(NdjsonExportPolicy::default())
        .export::<User, _>(&search, query.raw(), &scope, &mut bytes)
        .await?;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(descriptor.content_type),
    );
    if let Ok(value) = HeaderValue::from_str(&descriptor.content_disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok((headers, bytes))
}

async fn query_description() -> Result<Json<serde_json::Value>, WebError> {
    Ok(Json(
        sift_query::metadata::openapi::<User>(&QueryPolicy::default())?,
    ))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Keep a single connection so the in-memory SQLite database persists across requests.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::query(
        "CREATE TABLE app_user (
            id INTEGER PRIMARY KEY,
            username TEXT NOT NULL,
            status INTEGER NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0
        )",
    )
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO app_user (id, username, status, deleted) VALUES
            (1, 'alice', 1, 0),
            (2, 'bob', 1, 0),
            (3, 'cara', 2, 0),
            (4, 'dave', 1, 0),
            (5, 'eve', 2, 1)",
    )
    .execute(&pool)
    .await?;

    let app = Router::new()
        .route("/users", get(list_users).post(list_users))
        .route("/users/map", get(list_users_map).post(list_users_map))
        .route("/users/export.csv", get(export_csv))
        .route("/users/export.ndjson", get(export_ndjson))
        .route("/users/query-description", get(query_description))
        .with_state(SqliteSiftQuery::new(pool));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    println!("Listening on http://127.0.0.1:3000");
    println!("Try: curl 'http://127.0.0.1:3000/users?status=1&size=10'");
    println!("     curl 'http://127.0.0.1:3000/users/export.ndjson?status=1'");
    axum::serve(listener, app).await?;
    Ok(())
}
