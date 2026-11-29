extern crate sift_query_core as sift_query;
use sift_query_core::{FieldId, FieldRef, RawParams, RowValue, ScalarKind, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::{NdjsonExportPolicy, NdjsonExporter, SqliteSiftQuery};

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "scores s", default_order = "id:asc", stable_order = "id:asc")]
struct Score {
    #[search_field(column = "s.id", sortable, operators = [Eq])]
    id: i64,
    #[search_field(column = "s.points", operators = [Eq, Ge])]
    points: i32,
}

#[tokio::test]
async fn sqlite_sum_evaluates_filtered_and_empty_scopes() {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE scores (id INTEGER NOT NULL, points INTEGER NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO scores (id, points) VALUES (1, 10), (2, 20), (3, 35)")
        .execute(&pool)
        .await
        .unwrap();

    let search = SqliteSiftQuery::new(pool);
    let all = search
        .parse::<Score>(&RawParams::parse("").unwrap())
        .unwrap();
    assert_eq!(
        search
            .sum(
                &all,
                &ServerScope::unrestricted(),
                FieldRef::<Score, i32, ScalarKind>::new(FieldId(1)),
            )
            .await
            .unwrap(),
        Some(RowValue::I64(65))
    );

    let filtered = search
        .parse::<Score>(&RawParams::parse("points=20&points-op=ge").unwrap())
        .unwrap();
    assert_eq!(
        search
            .sum(
                &filtered,
                &ServerScope::unrestricted(),
                FieldRef::<Score, i32, ScalarKind>::new(FieldId(1)),
            )
            .await
            .unwrap(),
        Some(RowValue::I64(55))
    );

    let empty = search
        .parse::<Score>(&RawParams::parse("points=999").unwrap())
        .unwrap();
    assert_eq!(
        search
            .sum(
                &empty,
                &ServerScope::unrestricted(),
                FieldRef::<Score, i32, ScalarKind>::new(FieldId(1)),
            )
            .await
            .unwrap(),
        None
    );

    let mut buffer = Vec::new();
    let exported = NdjsonExporter::new(NdjsonExportPolicy::default())
        .export(
            &search,
            &filtered,
            &ServerScope::unrestricted(),
            &mut buffer,
        )
        .await
        .unwrap();
    assert_eq!(exported, 2);
    assert_eq!(
        String::from_utf8(buffer).unwrap(),
        "{\"id\":2,\"points\":20}\n{\"id\":3,\"points\":35}\n"
    );
}

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "scores s", default_order = "id:asc", stable_order = "id:asc")]
struct ScoreWithSqlxAttrs {
    #[search_field(column = "s.id", sortable, operators = [Eq])]
    #[sqlx(try_from = "i64", rename = "row_id")]
    id: i64,
    #[search_field(column = "s.points", operators = [Eq, Ge])]
    #[sqlx(try_from = "i64")]
    points: i32,
    #[search_field(column = "s.id", kind = FilterOnly, operators = [Ge])]
    #[sqlx(rename = "unused_filter", skip)]
    min_id: sift_query_core::FilterOnly<i64>,
}

#[tokio::test]
async fn derive_coexists_with_value_carrying_sqlx_attributes() {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE scores (id INTEGER NOT NULL, points INTEGER NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO scores (id, points) VALUES (1, 10), (2, 25)")
        .execute(&pool)
        .await
        .unwrap();

    let search = SqliteSiftQuery::new(pool);
    let query = search
        .parse::<ScoreWithSqlxAttrs>(&RawParams::parse("min_id=2&min_id-op=ge").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(page.data.len(), 1);
    assert_eq!(page.data[0].id, 2);
    assert_eq!(page.data[0].points, 25);
}
