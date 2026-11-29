extern crate sift_query_core as sift_query;

use sift_query_derive::SearchEntity;
use sift_query_sqlx_common::{ContextPoolRouter, PoolRouteError, PoolRouterTable, PoolSelector};

#[derive(Debug, SearchEntity)]
#[search_entity(stable_order = "id:asc")]
struct Routed {
    #[search_field(sortable, operators = [Eq])]
    id: i64,
}

#[derive(Debug, SearchEntity)]
#[search_entity(stable_order = "id:asc")]
struct Unrouted {
    #[search_field(sortable, operators = [Eq])]
    id: i64,
}

struct EmptySelector;
impl PoolSelector<u8> for EmptySelector {
    fn select_pool(
        &self,
        _: &'static sift_query::EntityMeta,
        _: &u8,
    ) -> Result<String, PoolRouteError> {
        Ok(String::new())
    }
}

struct FixedSelector(&'static str);
impl PoolSelector<u8> for FixedSelector {
    fn select_pool(
        &self,
        _: &'static sift_query::EntityMeta,
        _: &u8,
    ) -> Result<String, PoolRouteError> {
        Ok(self.0.to_owned())
    }
}

struct FailingSelector;
impl PoolSelector<u8> for FailingSelector {
    fn select_pool(
        &self,
        _: &'static sift_query::EntityMeta,
        _: &u8,
    ) -> Result<String, PoolRouteError> {
        Err(PoolRouteError::Rejected("tenant mismatch".to_owned()))
    }
}

#[test]
fn pool_names_are_validated_strictly() {
    for bad in ["", "../bad", "a b", "a.b", "a/b", "a\u{0}b", "pool!"] {
        assert!(
            matches!(
                ContextPoolRouter::<u8>::default().register_pool(bad),
                Err(PoolRouteError::InvalidName)
            ),
            "{bad:?} must be rejected"
        );
    }
    let too_long = "p".repeat(65);
    assert!(matches!(
        ContextPoolRouter::<u8>::default().register_pool(too_long),
        Err(PoolRouteError::InvalidName)
    ));
    let exact = "p".repeat(64);
    assert!(
        ContextPoolRouter::<u8>::default()
            .register_pool(exact)
            .is_ok()
    );
    for good in ["primary", "read-replica", "pool_2", "A9"] {
        assert!(
            ContextPoolRouter::<u8>::default()
                .register_pool(good)
                .is_ok()
        );
    }
}

#[test]
fn first_registered_pool_becomes_the_default() {
    let router = ContextPoolRouter::<u8>::default()
        .register_pool("primary")
        .unwrap()
        .register_pool("archive")
        .unwrap();
    // No explicit route: the entity falls back to the first pool.
    assert_eq!(router.route_for::<Routed>(), Some("primary"));
    // Duplicate registration fails closed.
    assert!(matches!(
        router.clone().register_pool("archive"),
        Err(PoolRouteError::DuplicateName(name)) if name == "archive"
    ));
}

#[test]
fn with_default_requires_a_registered_pool() {
    let router = ContextPoolRouter::<u8>::default()
        .register_pool("primary")
        .unwrap()
        .register_pool("archive")
        .unwrap()
        .with_default("archive")
        .unwrap();
    assert_eq!(router.route_for::<Routed>(), Some("archive"));
    assert!(matches!(
        router.with_default("missing"),
        Err(PoolRouteError::MissingPool(name)) if name == "missing"
    ));
}

#[test]
fn route_entity_requires_a_registered_pool() {
    let router = ContextPoolRouter::<u8>::default()
        .register_pool("primary")
        .unwrap();
    assert!(matches!(
        router.clone().route_entity::<Routed>("ghost"),
        Err(PoolRouteError::MissingPool(name)) if name == "ghost"
    ));
    let router = router.route_entity::<Routed>("primary").unwrap();
    assert_eq!(router.route_for::<Routed>(), Some("primary"));
    assert_eq!(
        router.route_for::<Unrouted>(),
        Some("primary"),
        "falls back to default"
    );
}

#[test]
fn select_prefers_non_empty_selector_results_but_validates_membership() {
    let router = ContextPoolRouter::<u8>::default()
        .register_pool("primary")
        .unwrap()
        .register_pool("archive")
        .unwrap()
        .route_entity::<Routed>("archive")
        .unwrap();

    // Empty selector result falls back to the entity route.
    assert_eq!(
        router.select::<Routed, _>(&0, &EmptySelector).unwrap(),
        "archive"
    );
    // A valid selector result wins over the entity route.
    assert_eq!(
        router
            .select::<Routed, _>(&0, &FixedSelector("primary"))
            .unwrap(),
        "primary"
    );
    // Selecting an unregistered pool is an error, never a silent fallback.
    assert!(matches!(
        router.select::<Routed, _>(&0, &FixedSelector("ghost")),
        Err(PoolRouteError::MissingPool(name)) if name == "ghost"
    ));
    // Selector failures propagate.
    assert!(matches!(
        router.select::<Routed, _>(&0, &FailingSelector),
        Err(PoolRouteError::Rejected(reason)) if reason == "tenant mismatch"
    ));
    // Entities without any route or default fail closed.
    let empty = ContextPoolRouter::<u8>::default();
    assert!(matches!(
        empty.select::<Routed, _>(&0, &EmptySelector),
        Err(PoolRouteError::MissingEntity(_))
    ));
}

#[test]
fn pool_router_table_resolves_entity_and_named_searchers() {
    let table = PoolRouterTable::default()
        .register_named("primary", 1_u8)
        .unwrap()
        .register_named("archive", 2_u8)
        .unwrap()
        .route_entity::<Routed>("archive")
        .unwrap()
        .with_default_named("primary")
        .unwrap();
    assert!(table.has_default());
    assert_eq!(table.named_count(), 2);
    assert_eq!(table.route_count(), 1);
    assert_eq!(*table.searcher::<Routed>().unwrap(), 2);
    assert_eq!(
        *table.searcher::<Unrouted>().unwrap(),
        1,
        "default fallback"
    );
    assert_eq!(*table.named_searcher("primary").unwrap(), 1);
    assert!(matches!(
        table.named_searcher("ghost"),
        Err(PoolRouteError::MissingPool(name)) if name == "ghost"
    ));
    assert!(matches!(
        table.clone().register_named("primary", 3_u8),
        Err(PoolRouteError::DuplicateName(name)) if name == "primary"
    ));
    assert!(matches!(
        table.clone().route_entity::<Unrouted>("ghost"),
        Err(PoolRouteError::MissingPool(name)) if name == "ghost"
    ));
    assert!(matches!(
        table.clone().with_default_named("ghost"),
        Err(PoolRouteError::MissingPool(name)) if name == "ghost"
    ));
    assert!(matches!(
        table.clone().register_named("bad name", 3_u8),
        Err(PoolRouteError::InvalidName)
    ));
    let empty = PoolRouterTable::<u8>::default();
    assert!(!empty.has_default());
    assert!(matches!(
        empty.searcher::<Routed>(),
        Err(PoolRouteError::MissingEntity(_))
    ));
}

#[test]
fn searcher_with_context_fails_closed_on_unregistered_pools() {
    let table = PoolRouterTable::default()
        .register_named("primary", 1_u8)
        .unwrap()
        .register_named("archive", 2_u8)
        .unwrap()
        .route_entity::<Routed>("archive")
        .unwrap()
        .with_default_named("primary")
        .unwrap();
    // Empty selector output resolves through entity route/default.
    assert_eq!(
        *table
            .searcher_with_context::<Routed, _>(&0, &EmptySelector)
            .unwrap(),
        2
    );
    assert_eq!(
        *table
            .searcher_with_context::<Unrouted, _>(&0, &EmptySelector)
            .unwrap(),
        1
    );
    assert_eq!(
        *table
            .searcher_with_context::<Routed, _>(&0, &FixedSelector("primary"))
            .unwrap(),
        1
    );
    assert!(matches!(
        table.searcher_with_context::<Routed, _>(&0, &FixedSelector("ghost")),
        Err(PoolRouteError::MissingPool(name)) if name == "ghost"
    ));
}
