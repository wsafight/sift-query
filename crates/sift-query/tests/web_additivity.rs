//! Feature-additivity contract for the umbrella web surface.
//!
//! `sift_query::web` and its flat re-exports must exist and behave identically
//! no matter which backend features are enabled. `public_error` and
//! `public_error_diagnostic` are generic over `PublicErrorMapping`, so these
//! tests compile for every backend combination and pin the mapping for both
//! the portable error enum and the PostgreSQL error enum.

use sift_query::{public_error, public_error_diagnostic};

#[cfg(feature = "mysql")]
type PortableError = sift_query::MySqlSearchError;
#[cfg(all(not(feature = "mysql"), feature = "sqlite"))]
type PortableError = sift_query::SqliteSearchError;

fn classify<E: sift_query::PublicErrorMapping>(error: &E) -> u16 {
    public_error(error).status
}

#[cfg(any(feature = "mysql", feature = "sqlite"))]
mod portable {
    use super::{PortableError, classify, public_error, public_error_diagnostic};
    use sift_query::{ParamError, TimeoutStage};

    #[test]
    fn umbrella_web_module_and_flat_exports_are_the_same_items() {
        let _: fn(&PortableError) -> sift_query::web::PublicError = sift_query::web::public_error;
        let _: fn(&PortableError) -> sift_query::web::PublicError = public_error;
        let _: fn(&PortableError) -> sift_query::web::ParamDiagnostic = public_error_diagnostic;
    }

    #[test]
    fn public_error_maps_portable_search_error() {
        let timeout = PortableError::Timeout(TimeoutStage::ListQuery);
        let public = public_error(&timeout);
        assert_eq!(public.status, 504);
        assert_eq!(public.code, "query_timeout");

        let param = PortableError::Param(ParamError::QueryTooLong);
        assert_eq!(public_error(&param).status, 413);
        assert_eq!(public_error_diagnostic(&param).reason, "query_too_long");

        let unknown = PortableError::Param(ParamError::ProjectionNotAllowed);
        assert_eq!(public_error(&unknown).status, 400);
    }

    #[test]
    fn classify_is_generic_over_backend_error_types() {
        assert_eq!(classify(&PortableError::Timeout(TimeoutStage::Scan)), 504);
    }
}

#[cfg(feature = "postgres")]
mod postgres {
    use super::{classify, public_error, public_error_diagnostic};
    use sift_query::{ParamError, PgSearchError, TimeoutStage};

    #[test]
    fn umbrella_web_module_and_flat_exports_are_the_same_items() {
        let _: fn(&PgSearchError) -> sift_query::web::PublicError = sift_query::web::public_error;
        let _: fn(&PgSearchError) -> sift_query::web::PublicError = public_error;
        let _: fn(&PgSearchError) -> sift_query::web::ParamDiagnostic = public_error_diagnostic;
    }

    #[test]
    fn public_error_maps_postgres_search_error_with_identical_rules() {
        let timeout = PgSearchError::Timeout(TimeoutStage::Scan);
        let public = public_error(&timeout);
        assert_eq!(public.status, 504);
        assert_eq!(public.code, "query_timeout");

        let param = PgSearchError::Param(ParamError::QueryTooLong);
        assert_eq!(public_error(&param).status, 413);
        assert_eq!(public_error_diagnostic(&param).reason, "query_too_long");
    }

    #[cfg(any(feature = "mysql", feature = "sqlite"))]
    #[test]
    fn postgres_and_portable_errors_classify_identically() {
        use super::PortableError;

        assert_eq!(
            classify(&PgSearchError::Timeout(TimeoutStage::Scan)),
            classify(&PortableError::Timeout(TimeoutStage::Scan))
        );
    }
}

#[cfg(not(any(feature = "postgres", feature = "mysql", feature = "sqlite")))]
#[test]
fn web_surface_exists_without_a_database_backend() {
    // Framework-only consumers (axum/actix-web/poem without a database
    // backend) still get the parameter extraction and error types.
    let _config = sift_query::web::SearchParamConfig::default();
}
