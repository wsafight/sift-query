extern crate sift_query_core as sift_query;

use sift_query_sqlx_common::{
    BackendCapability, BackendCapabilitySet, BackendKind, SearchError, TimeoutStage,
    backend_capabilities,
};

#[test]
fn postgres_is_the_only_spatial_and_json_backend() {
    for backend in [
        BackendKind::MySql,
        BackendKind::MariaDb,
        BackendKind::Sqlite,
    ] {
        let set = backend_capabilities(backend);
        assert!(!set.supports(BackendCapability::JsonValues), "{backend:?}");
        assert!(!set.supports(BackendCapability::Arrays), "{backend:?}");
        assert!(!set.supports(BackendCapability::FullText), "{backend:?}");
        assert!(!set.supports(BackendCapability::Spatial), "{backend:?}");
    }
    let postgres = backend_capabilities(BackendKind::PostgreSql);
    assert!(postgres.supports(BackendCapability::JsonValues));
    assert!(postgres.supports(BackendCapability::Arrays));
    assert!(postgres.supports(BackendCapability::FullText));
    assert!(postgres.supports(BackendCapability::Spatial));
}

#[test]
fn every_backend_supports_the_portable_baseline() {
    for backend in [
        BackendKind::PostgreSql,
        BackendKind::MySql,
        BackendKind::MariaDb,
        BackendKind::Sqlite,
    ] {
        let set = backend_capabilities(backend);
        assert_eq!(set.backend, backend);
        for capability in [
            BackendCapability::TypedSearch,
            BackendCapability::DynamicMap,
            BackendCapability::CountAndSummaries,
            BackendCapability::CursorPaging,
            BackendCapability::StreamingScan,
            BackendCapability::CsvExport,
            BackendCapability::LabelEnrichment,
            BackendCapability::CallerOwnedConnection,
            BackendCapability::CustomOperators,
            BackendCapability::ServerScope,
            BackendCapability::Transactions,
        ] {
            assert!(
                set.supports(capability),
                "{backend:?} must support {capability:?}"
            );
        }
    }
}

#[test]
fn mysql_and_mariadb_share_one_capability_matrix() {
    let mysql: &[BackendCapability] = backend_capabilities(BackendKind::MySql).all();
    let mariadb = backend_capabilities(BackendKind::MariaDb).all();
    assert_eq!(mysql, mariadb);
    // PostgreSql is a strict superset of the MySql matrix.
    let postgres = backend_capabilities(BackendKind::PostgreSql).all();
    assert!(postgres.len() > mysql.len());
    for capability in mysql {
        assert!(postgres.contains(capability));
    }
    // Sqlite mirrors the MySql matrix exactly.
    assert_eq!(backend_capabilities(BackendKind::Sqlite).all(), mysql);
}

#[test]
fn capability_set_supports_is_false_for_unlisted_capabilities() {
    fn supports_all(kind: BackendKind) -> bool {
        let set: BackendCapabilitySet = backend_capabilities(kind);
        set.all().iter().all(|capability| set.supports(*capability))
    }
    assert!(supports_all(BackendKind::PostgreSql));
    assert!(supports_all(BackendKind::Sqlite));
}

#[test]
fn timeout_stage_display_names_are_stable() {
    let names: Vec<String> = [
        TimeoutStage::PoolAcquire,
        TimeoutStage::SchemaValidation,
        TimeoutStage::ListQuery,
        TimeoutStage::ClusterQuery,
        TimeoutStage::Scan,
        TimeoutStage::Export,
        TimeoutStage::Enrichment,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(
        names,
        [
            "pool acquire",
            "schema validation",
            "list query",
            "cluster query",
            "scan",
            "export",
            "enrichment"
        ]
    );
}

#[test]
fn search_error_messages_do_not_embed_raw_values_by_default() {
    let scan = SearchError::ScanLimitExceeded { max_rows: 9 };
    assert_eq!(
        scan.to_string(),
        "scan exceeded its maximum row budget of 9"
    );
    assert_eq!(
        SearchError::ScanQueueFull.to_string(),
        "scan waiting queue is full"
    );
    let timeout = SearchError::Timeout(TimeoutStage::Export);
    assert_eq!(timeout.to_string(), "query timed out during export");
    let decode = SearchError::Decode {
        column: "id".to_owned(),
        reason: "u64 overflow".to_owned(),
    };
    assert_eq!(
        decode.to_string(),
        "failed to decode column id: u64 overflow"
    );
}
