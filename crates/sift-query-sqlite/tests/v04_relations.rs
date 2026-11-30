extern crate sift_query_core as sift_query;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sift_query_core::{CursorCodec, QueryPolicy, RawParams, RowValue, ServerScope};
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
    for (id, cat, price, tenant) in [
        (1, "books", 10, 1),
        (2, "books", 25, 1),
        (3, "electronics", 120, 1),
        (4, "toys", 5, 1),
        (5, "books", 55, 1),
        (6, "electronics", 80, 1),
        (7, "books", 30, 2),
    ] {
        sqlx::query("INSERT INTO items VALUES (?, ?, ?, ?)")
            .bind(id)
            .bind(cat)
            .bind(price)
            .bind(tenant)
            .execute(&pool)
            .await
            .unwrap();
    }
    let codec = CursorCodec::new(b"01234567890123456789012345678901").unwrap();
    let policy = QueryPolicy::default().with_cursor_codec(codec);
    SqliteSiftQuery::new(pool).with_policy(policy, SqliteExecutionPolicy::default())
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

struct CountingLoader {
    calls: Arc<AtomicUsize>,
    delay: Option<Duration>,
    items_per_key: usize,
}

impl RelationLoader for CountingLoader {
    fn load_many(
        &self,
        _relation: &'static str,
        keys: Vec<String>,
        _context: EnrichContext,
    ) -> ExtensionFuture<BTreeMap<String, Vec<RowValue>>> {
        let calls = self.calls.clone();
        let delay = self.delay;
        let items_per_key = self.items_per_key;
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            if let Some(d) = delay {
                tokio::time::sleep(d).await;
            }
            let mut out = BTreeMap::new();
            for key in keys {
                if key == "1" {
                    let vals = (0..items_per_key)
                        .map(|i| RowValue::Text(format!("val-{i}")))
                        .collect();
                    out.insert(key, vals);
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

#[tokio::test]
async fn sqlite_relation_enricher_policies_limits_timeouts_and_empty_page() {
    // Config validation
    assert!(
        RelationEnricher::new(
            "",
            "id",
            "tags",
            RelationCardinality::BelongsTo,
            MockTagsLoader
        )
        .is_err()
    );
    assert!(
        RelationEnricher::new(
            "tags",
            "id",
            "tags",
            RelationCardinality::HasMany {
                max_items_per_key: 0
            },
            MockTagsLoader
        )
        .is_err()
    );
    assert!(
        RelationEnricher::new(
            "tags",
            "id",
            "tags",
            RelationCardinality::BelongsTo,
            MockTagsLoader
        )
        .unwrap()
        .with_max_keys(0)
        .is_err()
    );
    assert!(
        RelationEnricher::new(
            "tags",
            "id",
            "tags",
            RelationCardinality::BelongsTo,
            MockTagsLoader
        )
        .unwrap()
        .with_timeout(Duration::ZERO)
        .is_err()
    );

    // BelongsTo + KeepUnset: row 1 gets scalar, row 2 omits target field
    let belongs_keep = RelationEnricher::new(
        "primary_tag",
        "id",
        "primary_tag",
        RelationCardinality::BelongsTo,
        MockTagsLoader,
    )
    .unwrap()
    .with_missing_policy(MissingRelationPolicy::KeepUnset);
    let page = setup_db()
        .await
        .with_page_enricher(belongs_keep)
        .search_map::<Item>(
            &RawParams::parse("page=1&size=2").unwrap(),
            &ServerScope::unrestricted(),
        )
        .await
        .unwrap();
    assert_eq!(
        page.data[0].get("primary_tag"),
        Some(&RowValue::Text("featured".to_owned()))
    );
    assert!(!page.data[1].contains_key("primary_tag"));

    // MissingRelationPolicy::Error fails when row 2 has no relation
    let belongs_err = RelationEnricher::new(
        "primary_tag",
        "id",
        "primary_tag",
        RelationCardinality::BelongsTo,
        MockTagsLoader,
    )
    .unwrap()
    .with_missing_policy(MissingRelationPolicy::Error);
    assert!(
        setup_db()
            .await
            .with_page_enricher(belongs_err)
            .search_map::<Item>(
                &RawParams::parse("page=1&size=2").unwrap(),
                &ServerScope::unrestricted(),
            )
            .await
            .is_err()
    );

    // max_keys exceeded returns error
    let tiny_keys = RelationEnricher::new(
        "tags",
        "id",
        "tags",
        RelationCardinality::HasMany {
            max_items_per_key: 10,
        },
        MockTagsLoader,
    )
    .unwrap()
    .with_max_keys(1)
    .unwrap();
    assert!(
        setup_db()
            .await
            .with_page_enricher(tiny_keys)
            .search_map::<Item>(
                &RawParams::parse("page=1&size=2").unwrap(),
                &ServerScope::unrestricted(),
            )
            .await
            .is_err()
    );

    // max_items_per_key exceeded returns error
    let calls = Arc::new(AtomicUsize::new(0));
    let too_many_items = RelationEnricher::new(
        "tags",
        "id",
        "tags",
        RelationCardinality::HasMany {
            max_items_per_key: 2,
        },
        CountingLoader {
            calls: calls.clone(),
            delay: None,
            items_per_key: 3,
        },
    )
    .unwrap();
    assert!(
        setup_db()
            .await
            .with_page_enricher(too_many_items)
            .search_map::<Item>(
                &RawParams::parse("page=1&size=1").unwrap(),
                &ServerScope::unrestricted(),
            )
            .await
            .is_err()
    );

    // Timeout returns error
    let slow = RelationEnricher::new(
        "tags",
        "id",
        "tags",
        RelationCardinality::BelongsTo,
        CountingLoader {
            calls: calls.clone(),
            delay: Some(Duration::from_millis(200)),
            items_per_key: 1,
        },
    )
    .unwrap()
    .with_timeout(Duration::from_millis(20))
    .unwrap();
    assert!(
        setup_db()
            .await
            .with_page_enricher(slow)
            .search_map::<Item>(
                &RawParams::parse("page=1&size=1").unwrap(),
                &ServerScope::unrestricted(),
            )
            .await
            .is_err()
    );

    // Empty page does NOT invoke loader
    let empty_calls = Arc::new(AtomicUsize::new(0));
    let skip_empty = RelationEnricher::new(
        "tags",
        "id",
        "tags",
        RelationCardinality::BelongsTo,
        CountingLoader {
            calls: empty_calls.clone(),
            delay: None,
            items_per_key: 1,
        },
    )
    .unwrap();
    let empty_page = setup_db()
        .await
        .with_page_enricher(skip_empty)
        .search_map::<Item>(
            &RawParams::parse("category=none&page=1&size=2").unwrap(),
            &ServerScope::unrestricted(),
        )
        .await
        .unwrap();
    assert_eq!(empty_page.data.len(), 0);
    assert_eq!(empty_calls.load(Ordering::SeqCst), 0);
}
