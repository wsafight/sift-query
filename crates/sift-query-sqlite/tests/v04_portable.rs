extern crate sift_query_core as sift_query;

use sift_query_core::{
    BucketEntry, CursorCodec, FacetRequest, NumericBucketRequest, QueryPolicy, RawParams, RowValue,
    ServerScope,
};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::{SqliteExecutionPolicy, SqliteSiftQuery};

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

#[tokio::test]
async fn sqlite_composite_order_and_map_cursor_walk_forward_and_backward() {
    let search = setup_db().await;
    let scope = ServerScope::<Item>::builder(sift_query_core::ScopeLimits::default())
        .eq(ItemFields::TENANT_ID, 1_i64)
        .build()
        .unwrap();

    // Composite order: category:desc,id:asc -> music(5,6), games(3,4), books(1,2)
    let p1 = search
        .search_map_cursor::<Item>(
            &RawParams::parse("orderBy=category:desc,id:asc&cursor=&size=2").unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(
        p1.data
            .iter()
            .map(|r| r.get("id").cloned())
            .collect::<Vec<_>>(),
        vec![Some(RowValue::I64(5)), Some(RowValue::I64(6))]
    );
    assert!(p1.has_more);
    assert!(!p1.has_prev);

    let p2 = search
        .search_map_cursor::<Item>(
            &RawParams::parse(&format!(
                "orderBy=category:desc,id:asc&cursor={}&size=2",
                p1.next_cursor.as_deref().unwrap()
            ))
            .unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(
        p2.data
            .iter()
            .map(|r| r.get("id").cloned())
            .collect::<Vec<_>>(),
        vec![Some(RowValue::I64(3)), Some(RowValue::I64(4))]
    );
    assert!(p2.has_more);
    assert!(p2.has_prev);

    let p3 = search
        .search_map_cursor::<Item>(
            &RawParams::parse(&format!(
                "orderBy=category:desc,id:asc&cursor={}&size=2",
                p2.next_cursor.as_deref().unwrap()
            ))
            .unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(
        p3.data
            .iter()
            .map(|r| r.get("id").cloned())
            .collect::<Vec<_>>(),
        vec![Some(RowValue::I64(1)), Some(RowValue::I64(2))]
    );
    assert!(!p3.has_more);
    assert!(p3.has_prev);

    // Walk backward from p3 -> p2 -> p1
    let back2 = search
        .search_map_cursor::<Item>(
            &RawParams::parse(&format!(
                "orderBy=category:desc,id:asc&cursor={}&size=2",
                p3.prev_cursor.as_deref().unwrap()
            ))
            .unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(
        back2
            .data
            .iter()
            .map(|r| r.get("id").cloned())
            .collect::<Vec<_>>(),
        vec![Some(RowValue::I64(3)), Some(RowValue::I64(4))]
    );
    assert!(back2.has_prev);
    assert!(back2.has_more);

    let back1 = search
        .search_map_cursor::<Item>(
            &RawParams::parse(&format!(
                "orderBy=category:desc,id:asc&cursor={}&size=2",
                back2.prev_cursor.as_deref().unwrap()
            ))
            .unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(
        back1
            .data
            .iter()
            .map(|r| r.get("id").cloned())
            .collect::<Vec<_>>(),
        vec![Some(RowValue::I64(5)), Some(RowValue::I64(6))]
    );
    assert!(!back1.has_prev);
    assert!(back1.has_more);

    // Empty result set
    let empty = search
        .search_cursor::<Item>(
            &RawParams::parse("category=nonexistent&cursor=&size=2").unwrap(),
            &scope,
        )
        .await
        .unwrap();
    assert!(empty.data.is_empty());
    assert!(!empty.has_more);
    assert!(!empty.has_prev);
    assert!(empty.next_cursor.is_none());
    assert!(empty.prev_cursor.is_none());
}

#[tokio::test]
async fn sqlite_disjunctive_facet_preserves_other_filters_and_computes_other_count() {
    let search = setup_db().await;
    let scope = ServerScope::<Item>::builder(sift_query_core::ScopeLimits::default())
        .eq(ItemFields::TENANT_ID, 1_i64)
        .build()
        .unwrap();

    // User filters: category=books AND price>20.
    // Disjunctive facet on category must drop `category=books` while KEEPING `price>20` AND `tenant_id=1`.
    // Matching rows with tenant_id=1 & price>20: id=2 (books,25), id=3 (games,55), id=4 (games,120), id=6 (music,80) -> 4 rows.
    // With limit=1, top bucket is games (2), and other_count = 2 (books:1 + music:1).
    let raw = RawParams::parse("category=books&price=20&price-op=gt").unwrap();
    let facets = search
        .facets::<Item>(
            &raw,
            &scope,
            &[FacetRequest::new(ItemFields::CATEGORY, 1).excluding_self_filter()],
        )
        .await
        .unwrap();
    assert_eq!(facets.len(), 1);
    assert_eq!(facets[0].buckets.len(), 1);
    assert_eq!(
        facets[0].buckets[0].value,
        RowValue::Text("games".to_owned())
    );
    assert_eq!(facets[0].buckets[0].count, 2);
    assert_eq!(facets[0].other_count, 2);

    // Non-matching scope yields empty facets
    let empty_scope = ServerScope::<Item>::builder(sift_query_core::ScopeLimits::default())
        .eq(ItemFields::TENANT_ID, 999_i64)
        .build()
        .unwrap();
    let empty_facets = search
        .facets::<Item>(
            &raw,
            &empty_scope,
            &[FacetRequest::new(ItemFields::CATEGORY, 5)],
        )
        .await
        .unwrap();
    assert_eq!(empty_facets.len(), 1);
    assert_eq!(empty_facets[0].buckets.len(), 0);
    assert_eq!(empty_facets[0].other_count, 0);

    // Validation: limit 0 rejected, > 8 requests rejected
    assert!(
        search
            .facets::<Item>(
                &RawParams::default(),
                &scope,
                &[FacetRequest::new(ItemFields::CATEGORY, 0)],
            )
            .await
            .is_err()
    );
    let nine = vec![FacetRequest::new(ItemFields::CATEGORY, 5); 9];
    assert!(
        search
            .facets::<Item>(&RawParams::default(), &scope, &nine)
            .await
            .is_err()
    );
}
