//! MySQL and MariaDB execution backend for `SiftQuery`.

use sqlx::mysql::{MySqlConnection, MySqlPool, MySqlPoolOptions, MySqlRow};

mod backend;
mod export;
mod router;
pub mod web {
    pub use sift_query_sqlx_common::web::*;
}

pub use backend::MySqlBackend;
pub use export::{CsvExporter, NdjsonExporter};
pub use router::MySqlPoolRouter;
#[cfg(feature = "metrics")]
pub use sift_query_sqlx_common::MetricsObserver;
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

sift_query_sqlx_common::define_portable_facade! {
    backend_name: "mysql",
    backend: MySqlBackend,
    policy: MySqlExecutionPolicy,
    executor: MySqlSiftQuery,
    pool: MySqlPool,
    pool_options: MySqlPoolOptions,
    connection: MySqlConnection,
    row: MySqlRow,
}
