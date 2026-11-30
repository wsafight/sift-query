//! PostgreSQL web adapter primitives shared by axum, actix-web, and poem.
//!
//! Request extraction and transport rules are re-exported directly from
//! `sift-query-sqlx-common`, while this module maps PostgreSQL's richer
//! internal error enum to public HTTP errors.

use sift_query_core::ParamError;
pub use sift_query_sqlx_common::web::{
    ParamDiagnostic, PublicError, PublicErrorMapping, QueryParams, SearchParamConfig, SearchParams,
    WebError, param_diagnostic, public_error, public_error_diagnostic,
};

use crate::PgSearchError;

impl From<PgSearchError> for WebError {
    fn from(error: PgSearchError) -> Self {
        Self(error.public_error())
    }
}

impl PublicErrorMapping for PgSearchError {
    fn public_error(&self) -> PublicError {
        match self {
            PgSearchError::Param(ParamError::QueryTooLong)
            | PgSearchError::Plan(sift_query_core::PlanError::Param(ParamError::QueryTooLong)) => {
                WebError::from(ParamError::QueryTooLong).0
            }
            PgSearchError::Param(_) | PgSearchError::Plan(sift_query_core::PlanError::Param(_)) => {
                PublicError::new(400, "invalid_query")
            }
            PgSearchError::Timeout(_)
            | PgSearchError::Extension(crate::ExtensionError::LabelTimeout) => {
                PublicError::new(504, "query_timeout")
            }
            PgSearchError::ScanLimitExceeded { .. } => PublicError::new(413, "scan_limit_exceeded"),
            PgSearchError::ScanQueueFull => PublicError::new(503, "service_unavailable"),
            _ => PublicError::new(500, "query_failed"),
        }
    }

    fn public_error_diagnostic(&self) -> ParamDiagnostic {
        match self {
            PgSearchError::Param(param)
            | PgSearchError::Plan(sift_query_core::PlanError::Param(param)) => {
                param_diagnostic(param)
            }
            other => {
                let public = other.public_error();
                ParamDiagnostic::new(public.status, public.code, public.code, None)
            }
        }
    }
}
