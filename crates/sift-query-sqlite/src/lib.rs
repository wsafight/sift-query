//! SQLite execution backend for `SiftQuery`.

use sqlx::sqlite::{SqliteConnection, SqlitePool, SqlitePoolOptions, SqliteRow};

mod backend;
mod export;
mod router;
pub mod web {
    pub use sift_query_sqlx_common::web::*;
}

pub use backend::SqliteBackend;
pub use export::{CsvExporter, NdjsonExporter};
pub use router::SqlitePoolRouter;
pub use sift_query_sqlx_common::{
    BackendCapability, BackendCapabilitySet, BackendKind, PoolRouteError, PoolSelector,
    backend_capabilities,
};
pub use sift_query_sqlx_common::{
    CsvColumn, CsvExportDescriptor, CsvExportPolicy, CursorPage, DictionaryLabelLoader,
    EnrichContext, ExportLimiter, ExtensionError, ExtensionFuture, Label, LabelEnricher,
    LabelFailurePolicy, LabelLoader, LabelTarget, MissingLabelPolicy, NdjsonExportDescriptor,
    NdjsonExportPolicy, Page, PageEnricher, QueryObservation, QueryObserver, RowMap, SearchError,
    SummaryValue, TimeoutStage, TypedPageEnricher,
};
pub use sift_query_sqlx_common::{ScanFuture, ScanPolicy, SearchStream};
#[cfg(feature = "metrics")]
pub use sift_query_sqlx_common::MetricsObserver;

sift_query_sqlx_common::define_portable_facade! {
    backend_name: "sqlite",
    backend: SqliteBackend,
    policy: SqliteExecutionPolicy,
    executor: SqliteSiftQuery,
    pool: SqlitePool,
    pool_options: SqlitePoolOptions,
    connection: SqliteConnection,
    row: SqliteRow,
}
