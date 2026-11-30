extern crate sift_query_core as sift_query;

use std::collections::BTreeMap;

use sift_query_core::{
    BucketEntry, CursorCodec, FacetRequest, NumericBucketRequest, QueryPolicy, RawParams, RowValue,
    ServerScope,
};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::{SqliteExecutionPolicy, SqliteSiftQuery};
use sift_query_sqlx_common::{
    EnrichContext, ExtensionFuture, MissingRelationPolicy, RelationCardinality, RelationEnricher,
    RelationLoader,
};

#[allow(dead_code)]
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "items", default_order = "id:asc", stable_order = "id:asc")]
struct Item {
    #[search_field(column = "id", sortable, operators = [Eq, Gt, Ge, Lt, Le])]
    id: i64,
    #[search_field(column = "category", sortable, operators = [Eq, InList])]
    category: String,
    #[search_field(column = "price", sortable, operators = [Eq, Gt, Lt])]
    price: i64,
    #[search_field(column = "tenant_id", sortable, operators = [Eq])]
    tenant_id: i64,
}

async fn setup_db() -> SqliteSiftQuery {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query(
        "CREATE TABLE items (id INTEGER NOT NULL, category TEXT NOT NULL, price INTEGER NOT NULL, tenant_id INTEGER NOT NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO items (id, category, price, tenant_id) VALUES
            (1, 'books', 10, 1),
            (2, 'books', 25, 1),
            (3, 'games', 55, 1),
            (4, 'games', 120, 1),
            (5, 'music', 5, 1),
            (6, 'music', 80, 1),
            (7, 'books', 30, 2)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let policy = QueryPolicy::default().with_cursor_codec(CursorCodec::new([7_u8; 32]).unwrap());
    SqliteSiftQuery::new(pool).with_policy(policy, SqliteExecutionPolicy::default())
}

#[tokio::test]
async fn sqlite_bidirectional_cursor_and_filter_binding() {
    let search = setup_db().await;
    let scope = ServerScope::<Item>::builder(sift_query_core::ScopeLimits::default())
        .eq(ItemFields::TENANT_ID, 1_i64)
        .build()
        .unwrap();

    // Page 1 (forward): ids 1, 2
    let p1 = search
        .search_cursor::<Item>(&RawParams::parse("cursor=&size=2").unwrap(), &scope)
        .await
        .unwrap();
    assert_eq!(p1.data.iter().map(|i| i.id).collect::<Vec<_>>(), vec![1, 2]);
    assert!(p1.has_more);
    assert!(!p1.has_prev);
    assert!(p1.prev_cursor.is_none());
    let c1 = p1.next_cursor.clone().unwrap();

    // Page 2 (forward): ids 3, 4
    let p2 = search
        .search_cursor::<Item>(
            &RawParams::parse(&format!("cursor={c1}&size=2")).unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(p2.data.iter().map(|i| i.id).collect::<Vec<_>>(), vec![3, 4]);
    assert!(p2.has_more);
    assert!(p2.has_prev);
    let c2_next = p2.next_cursor.clone().unwrap();
    let c2_prev = p2.prev_cursor.clone().unwrap();

    // Page 3 (forward): ids 5, 6 (end)
    let p3 = search
        .search_cursor::<Item>(
            &RawParams::parse(&format!("cursor={c2_next}&size=2")).unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(p3.data.iter().map(|i| i.id).collect::<Vec<_>>(), vec![5, 6]);
    assert!(!p3.has_more);
    assert!(p3.has_prev);

    // Go backward from Page 2 -> should return Page 1 (ids 1, 2) in original ASC order!
    let back1 = search
        .search_cursor::<Item>(
            &RawParams::parse(&format!("cursor={c2_prev}&size=2")).unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(
        back1.data.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert!(!back1.has_prev);
    assert!(back1.has_more);
    assert!(back1.next_cursor.is_some());

    // Reusing c1 with a different filter must be rejected!
    let err = search
        .search_cursor::<Item>(
            &RawParams::parse(&format!("category=books&cursor={c1}&size=2")).unwrap(),
            &scope,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("cursor filter predicate changed"));
}

#[tokio::test]
async fn sqlite_facets_with_disjunctive_self_exclusion_and_numeric_buckets() {
    let search = setup_db().await;
    let scope = ServerScope::<Item>::builder(sift_query_core::ScopeLimits::default())
        .eq(ItemFields::TENANT_ID, 1_i64)
        .build()
        .unwrap();

    // Filter by category=books, but request disjunctive facet on category:
    // server scope (tenant_id=1) MUST remain active (6 items, not 7),
    // while user filter category=books is excluded for the category facet!
    let raw = RawParams::parse("category=books").unwrap();
    let facets = search
        .facets::<Item>(
            &raw,
            &scope,
            &[
                FacetRequest::new(ItemFields::CATEGORY, 10).excluding_self_filter(),
                FacetRequest::new(ItemFields::CATEGORY, 10),
            ],
        )
        .await
        .unwrap();
    assert_eq!(facets.len(), 2);
    // Disjunctive: books=2, games=2, music=2 (tenant 2's book excluded by ServerScope!)
    assert_eq!(facets[0].buckets.len(), 3);
    assert_eq!(facets[0].other_count, 0);
    let total_disjunctive: i64 = facets[0].buckets.iter().map(|b| b.count).sum();
    assert_eq!(total_disjunctive, 6);

    // Non-disjunctive: only books=2
    assert_eq!(facets[1].buckets.len(), 1);
    assert_eq!(
        facets[1].buckets[0].value,
        RowValue::Text("books".to_owned())
    );
    assert_eq!(facets[1].buckets[0].count, 2);

    // Numeric buckets on price with boundaries [20, 100]
    let bucket_req = NumericBucketRequest::new(ItemFields::PRICE, [20_i64, 100_i64]).unwrap();
    let buckets = search
        .numeric_buckets::<Item>(&RawParams::default(), &scope, &[bucket_req])
        .await
        .unwrap();
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0].field, "price");
    assert_eq!(
        buckets[0].buckets,
        vec![
            BucketEntry::new("<20".to_owned(), 2),       // 5, 10
            BucketEntry::new("[20, 100)".to_owned(), 3), // 25, 55, 80
            BucketEntry::new(">=100".to_owned(), 1),     // 120
        ]
    );
}

struct MockTagsLoader;

impl RelationLoader for MockTagsLoader {
    fn load_many(
        &self,
        _relation: &'static str,
        keys: Vec<String>,
        _context: EnrichContext,
    ) -> ExtensionFuture<BTreeMap<String, Vec<RowValue>>> {
        Box::pin(async move {
            let mut out = BTreeMap::new();
            for key in keys {
                if key == "1" {
                    out.insert(
                        key,
                        vec![
                            RowValue::Text("featured".to_owned()),
                            RowValue::Text("sale".to_owned()),
                        ],
                    );
                }
            }
            Ok(out)
        })
    }
}

#[tokio::test]
async fn sqlite_relation_enricher_preloads_has_many_without_affecting_count() {
    let enricher = RelationEnricher::new(
        "item_tags",
        "id",
        "tags",
        RelationCardinality::HasMany {
            max_items_per_key: 10,
        },
        MockTagsLoader,
    )
    .unwrap()
    .with_missing_policy(MissingRelationPolicy::DefaultEmpty);

    let search = setup_db().await.with_page_enricher(enricher);
    let page = search
        .search_map::<Item>(
            &RawParams::parse("page=1&size=2").unwrap(),
            &ServerScope::unrestricted(),
        )
        .await
        .unwrap();
    assert_eq!(page.total_count, 7);
    assert_eq!(page.data.len(), 2);
    assert_eq!(
        page.data[0].get("tags"),
        Some(&RowValue::List(vec![
            RowValue::Text("featured".to_owned()),
            RowValue::Text("sale".to_owned()),
        ]))
    );
    assert_eq!(page.data[1].get("tags"), Some(&RowValue::List(Vec::new())));
}
