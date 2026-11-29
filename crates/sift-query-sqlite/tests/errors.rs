extern crate sift_query_core as sift_query;

use sift_query_core::{ParamError, RawParams, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::{SearchError, SqliteSiftQuery};

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "things", default_order = "id:asc", stable_order = "id:asc")]
struct Thing {
    #[search_field(column = "id", sortable, operators = [Eq, Between])]
    id: i64,
    #[search_field(column = "score", operators = [Eq, Ge])]
    score: i32,
    #[search_field(column = "name", operators = [Eq, StartWith])]
    name: String,
    #[search_field(column = "internal", filterable = false)]
    internal: String,
}

async fn fixture() -> SqliteSiftQuery {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query(
        "CREATE TABLE things (id INTEGER NOT NULL, score INTEGER NOT NULL, name TEXT NOT NULL, internal TEXT NOT NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO things (id, score, name, internal) VALUES (1, 10, 'a', 'x')")
        .execute(&pool)
        .await
        .unwrap();
    SqliteSiftQuery::new(pool)
}

fn parse_error(search: &SqliteSiftQuery, raw: &str) -> ParamError {
    let Err(error) = search.parse::<Thing>(&RawParams::parse(raw).unwrap()) else {
        panic!("{raw} must fail to parse")
    };
    error
}

#[tokio::test]
async fn unknown_field_and_unknown_operator_are_rejected() {
    let search = fixture().await;
    assert!(matches!(
        parse_error(&search, "nope=1"),
        ParamError::UnknownField(_)
    ));
    assert!(matches!(
        parse_error(&search, "score=1&score-op=xx"),
        ParamError::InvalidValue { .. }
    ));
    assert!(matches!(
        parse_error(&search, "someflag"),
        ParamError::UnknownField(_)
    ));
}

#[tokio::test]
async fn operator_not_allowed_on_field_is_rejected() {
    let search = fixture().await;
    assert!(matches!(
        parse_error(&search, "id=1&id-op=sw"),
        ParamError::OperatorNotAllowed { .. }
    ));
    assert!(matches!(
        parse_error(&search, "internal=x"),
        ParamError::NotFilterable(_)
    ));
}

#[tokio::test]
async fn wrong_arity_and_indexing_errors_are_rejected() {
    let search = fixture().await;
    // Between requires exactly two values.
    assert!(matches!(
        parse_error(&search, "id-op=bt&id-0=1"),
        ParamError::WrongArity { .. }
    ));
    // Indexed values must be contiguous from zero.
    assert!(matches!(
        parse_error(&search, "id-op=bt&id-0=1&id-2=3"),
        ParamError::NonContiguousIndex { .. }
    ));
    // Mixing repeated and indexed values conflicts.
    assert!(matches!(
        parse_error(&search, "id-op=bt&id=1&id-0=1&id-1=3"),
        ParamError::ConflictingParameters(_)
    ));
    // Duplicate control parameters are rejected.
    assert!(matches!(
        parse_error(&search, "size=5&size=6"),
        ParamError::DuplicateParameter(_)
    ));
}

#[tokio::test]
async fn invalid_scalar_values_and_ignore_case_misuse_are_rejected() {
    let search = fixture().await;
    assert!(matches!(
        parse_error(&search, "score=abc"),
        ParamError::InvalidValue { .. }
    ));
    // ignore_case is only valid for text fields.
    assert!(matches!(
        parse_error(&search, "score=10&score-ic=true"),
        ParamError::IgnoreCaseNotAllowed(_)
    ));
    assert!(matches!(
        parse_error(&search, "name=a&name-ic=maybe"),
        ParamError::InvalidValue { .. }
    ));
}

#[tokio::test]
async fn paging_and_sorting_contract_violations_are_rejected() {
    let search = fixture().await;
    // Entity max page size defaults to 100.
    assert!(matches!(
        parse_error(&search, "size=101"),
        ParamError::PagingOutOfRange(_)
    ));
    assert!(matches!(
        parse_error(&search, "page=0"),
        ParamError::PagingOutOfRange(_)
    ));
    assert!(matches!(
        parse_error(&search, "size=5&page=1&cursor=x"),
        ParamError::ConflictingParameters(_)
    ));
    assert!(matches!(
        parse_error(&search, "order=desc"),
        ParamError::ConflictingParameters(_)
    ));
    // `name` is not sortable and `score` is not declared sortable.
    assert!(matches!(
        parse_error(&search, "sort=name"),
        ParamError::NotSortable(_)
    ));
    assert!(matches!(
        parse_error(&search, "sort=id&order=sideways"),
        ParamError::InvalidValue { .. }
    ));
}

#[tokio::test]
async fn group_expression_errors_are_rejected() {
    let search = fixture().await;
    // Group referenced in gexpr but never defined.
    assert!(matches!(
        parse_error(&search, "a.score=1&gexpr=b"),
        ParamError::UndefinedGroup(_)
    ));
    // Group defined but never used in the expression.
    assert!(matches!(
        parse_error(&search, "a.score=1&b.score=2&gexpr=a"),
        ParamError::UnusedGroup(_)
    ));
    // Malformed expression.
    assert!(matches!(
        parse_error(&search, "a.score=1&gexpr=%28a"),
        ParamError::InvalidGroupExpr(_)
    ));
}

#[tokio::test]
async fn search_surfaces_parse_failures_as_param_errors() {
    let search = fixture().await;
    let Err(error) = search
        .search::<Thing>(
            &RawParams::parse("unknown=1").unwrap(),
            &ServerScope::unrestricted(),
        )
        .await
    else {
        panic!("search with unknown params must fail")
    };
    assert!(matches!(error, SearchError::Param(_)));
}

#[tokio::test]
async fn missing_table_maps_to_sql_error() {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    // Note: no CREATE TABLE; the entity references a missing table.
    let search = SqliteSiftQuery::new(pool);
    let query = search
        .parse::<Thing>(&RawParams::parse("size=5").unwrap())
        .unwrap();
    let Err(error) = search.search(&query, &ServerScope::unrestricted()).await else {
        panic!("querying a missing table must fail")
    };
    assert!(
        matches!(error, SearchError::Sql(_)),
        "expected SearchError::Sql, got {error:?}"
    );
}
