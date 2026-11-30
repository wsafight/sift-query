#![allow(clippy::doc_markdown)]
#![doc = include_str!("../README.md")]

pub use sift_query_core::*;
pub use sift_query_derive::{SearchEntity, SearchProjection, search_entities};

#[cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "sqlite",
    feature = "axum",
    feature = "actix-web",
    feature = "poem"
))]
pub use sift_query_sqlx_common::{
    BackendCapability, BackendCapabilitySet, BackendKind, CsvColumn, CsvExportDescriptor,
    CsvExportPolicy, CursorPage, DictionaryLabelLoader, EnrichContext, ExportLimiter,
    ExtensionError, ExtensionFuture, Label, LabelEnricher, LabelFailurePolicy, LabelLoader,
    LabelTarget, MissingLabelPolicy, MissingRelationPolicy, NdjsonExportDescriptor,
    NdjsonExportPolicy, Page, PageEnricher, QueryObservation, QueryObserver, RelationCardinality,
    RelationEnricher, RelationLoader, RowMap, ScanPolicy, SummaryValue, TimeoutStage,
    TypedPageEnricher, backend_capabilities,
};

// These web items are feature-additive: every backend maps its errors through
// the shared `PublicErrorMapping` trait, so `public_error` and
// `public_error_diagnostic` are generic and keep the same behavior no matter
// which backend features are combined. The `web` module itself is the
// framework-neutral common module; the PostgreSQL adapter re-exports the same
// items, so module and flat paths never diverge.
#[cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "sqlite",
    feature = "axum",
    feature = "actix-web",
    feature = "poem"
))]
pub use sift_query_sqlx_common::web::{
    self, ParamDiagnostic, PublicError, PublicErrorMapping, QueryParams, SearchParamConfig,
    SearchParams, WebError, param_diagnostic, public_error, public_error_diagnostic,
};

#[cfg(all(
    feature = "metrics",
    any(
        feature = "postgres",
        feature = "mysql",
        feature = "sqlite",
        feature = "axum",
        feature = "actix-web",
        feature = "poem"
    )
))]
pub use sift_query_sqlx_common::MetricsObserver;

#[cfg(feature = "postgres")]
pub use sift_query_sqlx::*;

#[cfg(feature = "postgres")]
pub use sift_query_sqlx::PgSearchError as SearchError;

#[cfg(feature = "mysql")]
pub use sift_query_mysql::{
    CsvExporter as MySqlCsvExporter, MySqlBackend, MySqlExecutionPolicy, MySqlPoolRouter,
    MySqlSiftQuery, NdjsonExporter as MySqlNdjsonExporter, ScanFuture as MySqlScanFuture,
    SearchError as MySqlSearchError, SearchStream as MySqlSearchStream,
};

#[cfg(feature = "sqlite")]
pub use sift_query_sqlite::{
    CsvExporter as SqliteCsvExporter, NdjsonExporter as SqliteNdjsonExporter,
    ScanFuture as SqliteScanFuture, SearchError as SqliteSearchError,
    SearchStream as SqliteSearchStream, SqliteBackend, SqliteExecutionPolicy, SqlitePoolRouter,
    SqliteSiftQuery,
};

#[doc(hidden)]
pub mod __private {
    pub use sift_query_core::__private::*;
}
