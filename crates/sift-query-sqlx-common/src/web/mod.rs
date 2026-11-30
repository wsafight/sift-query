//! Framework-neutral HTTP parameter validation and optional framework extractors.

use std::time::Duration;

use sift_query_core::{ParamError, QueryLimits, RawParams};

use crate::SearchError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryParams(pub RawParams);

impl QueryParams {
    pub fn parse(query: Option<&str>) -> Result<Self, ParamError> {
        RawParams::parse(query.unwrap_or_default()).map(Self)
    }

    pub fn parse_with_limits(
        query: Option<&str>,
        limits: &QueryLimits,
    ) -> Result<Self, ParamError> {
        RawParams::parse_with_limits(query.unwrap_or_default(), limits).map(Self)
    }

    #[must_use]
    pub fn raw(&self) -> &RawParams {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchParams(pub RawParams);

#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SearchParamConfig {
    pub limits: QueryLimits,
    pub body_timeout: Duration,
}

impl Default for SearchParamConfig {
    fn default() -> Self {
        Self {
            limits: QueryLimits::default(),
            body_timeout: Duration::from_secs(5),
        }
    }
}

impl SearchParamConfig {
    /// Builder-style setters keep the struct `#[non_exhaustive]` constructible:
    /// chain them on `Self::default()` instead of using struct literal syntax,
    /// which is unavailable outside the defining crate.
    #[must_use]
    pub fn with_limits(self, limits: QueryLimits) -> Self {
        Self { limits, ..self }
    }

    #[must_use]
    pub fn with_body_timeout(self, body_timeout: Duration) -> Self {
        Self {
            body_timeout,
            ..self
        }
    }
}

impl SearchParams {
    #[must_use]
    pub fn raw(&self) -> &RawParams {
        &self.0
    }

    pub fn validate_request(
        method: &str,
        query: Option<&str>,
        content_type: Option<&str>,
    ) -> Result<(), WebError> {
        match method {
            "GET" => Ok(()),
            "POST" => {
                if query.is_some_and(|query| !query.is_empty()) {
                    return Err(error(400, "conflicting_query_body"));
                }
                let mut parts = content_type.unwrap_or_default().split(';');
                if !parts
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
                    || parts.any(|part| {
                        let Some((name, value)) = part.trim().split_once('=') else {
                            return true;
                        };
                        !name.trim().eq_ignore_ascii_case("charset")
                            || !value.trim().trim_matches('"').eq_ignore_ascii_case("utf-8")
                    })
                {
                    return Err(error(415, "unsupported_query_media_type"));
                }
                Ok(())
            }
            _ => Err(error(405, "query_method_not_allowed")),
        }
    }

    pub fn parse_request(
        method: &str,
        query: Option<&str>,
        content_type: Option<&str>,
        body: &[u8],
        limits: &QueryLimits,
    ) -> Result<Self, WebError> {
        Self::validate_request(method, query, content_type)?;
        let input = if method == "GET" {
            query.unwrap_or_default()
        } else {
            if body.len() > limits.max_raw_query_bytes {
                return Err(error(413, "query_body_too_large"));
            }
            std::str::from_utf8(body).map_err(|_| WebError::from(ParamError::InvalidEncoding))?
        };
        RawParams::parse_with_limits(input, limits)
            .map(Self)
            .map_err(WebError::from)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PublicError {
    pub status: u16,
    pub code: &'static str,
}

impl PublicError {
    #[must_use]
    pub const fn new(status: u16, code: &'static str) -> Self {
        Self { status, code }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebError(pub PublicError);

impl std::fmt::Display for WebError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0.code)
    }
}
impl std::error::Error for WebError {}

impl From<SearchError> for WebError {
    fn from(error: SearchError) -> Self {
        Self(public_error(&error))
    }
}

/// Maps a backend-specific search error to a public, low-sensitivity HTTP
/// classification. Implemented once per backend error enum so that
/// [`public_error`] and [`public_error_diagnostic`] behave identically no
/// matter which backend features are enabled.
pub trait PublicErrorMapping {
    fn public_error(&self) -> PublicError;
    fn public_error_diagnostic(&self) -> ParamDiagnostic;
}

/// Classifies any backend search error as a public HTTP error.
///
/// This function is generic over the backend error type, so its signature is
/// stable across feature combinations: enabling an additional backend never
/// changes what it accepts.
#[must_use]
pub fn public_error<E: PublicErrorMapping>(error: &E) -> PublicError {
    error.public_error()
}

/// Opt-in, low-sensitivity diagnostics for any backend search error.
#[must_use]
pub fn public_error_diagnostic<E: PublicErrorMapping>(error: &E) -> ParamDiagnostic {
    error.public_error_diagnostic()
}

impl From<ParamError> for WebError {
    fn from(param_error: ParamError) -> Self {
        if param_error == ParamError::QueryTooLong {
            return error(413, "query_too_long");
        }
        Self(PublicError {
            status: 400,
            code: "invalid_query",
        })
    }
}

impl PublicError {
    #[must_use]
    pub fn body(self) -> String {
        format!("{{\"error\":{{\"code\":\"{}\"}}}}", self.code)
    }
}

impl PublicErrorMapping for SearchError {
    fn public_error(&self) -> PublicError {
        match self {
            Self::Param(ParamError::QueryTooLong)
            | Self::Plan(sift_query_core::PlanError::Param(ParamError::QueryTooLong)) => {
                PublicError {
                    status: 413,
                    code: "query_too_long",
                }
            }
            Self::Param(_) | Self::Plan(sift_query_core::PlanError::Param(_)) => PublicError {
                status: 400,
                code: "invalid_query",
            },
            Self::Timeout(_) | Self::Extension(crate::ExtensionError::LabelTimeout) => {
                PublicError {
                    status: 504,
                    code: "query_timeout",
                }
            }
            Self::ScanLimitExceeded { .. } => PublicError {
                status: 413,
                code: "scan_limit_exceeded",
            },
            Self::ScanQueueFull => PublicError {
                status: 503,
                code: "service_unavailable",
            },
            _ => PublicError {
                status: 500,
                code: "query_failed",
            },
        }
    }

    fn public_error_diagnostic(&self) -> ParamDiagnostic {
        match self {
            Self::Param(param) | Self::Plan(sift_query_core::PlanError::Param(param)) => {
                param_diagnostic(param)
            }
            other => {
                let public = other.public_error();
                ParamDiagnostic {
                    status: public.status,
                    code: public.code,
                    reason: public.code,
                    field: None,
                }
            }
        }
    }
}

/// Opt-in, low-sensitivity diagnostic details for public HTTP responses.
/// Exposes only the error category and (when applicable) the public field name;
/// internal SQL, column names, and raw parameter values are never included.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct ParamDiagnostic {
    pub status: u16,
    pub code: &'static str,
    pub reason: &'static str,
    pub field: Option<String>,
}

impl ParamDiagnostic {
    #[must_use]
    pub fn new(
        status: u16,
        code: &'static str,
        reason: &'static str,
        field: Option<String>,
    ) -> Self {
        Self {
            status,
            code,
            reason,
            field,
        }
    }
}

#[must_use]
pub fn param_diagnostic(error: &ParamError) -> ParamDiagnostic {
    let public = WebError::from(error.clone()).0;
    let (reason, field) = match error {
        ParamError::QueryTooLong => ("query_too_long", None),
        ParamError::InvalidEncoding => ("invalid_encoding", None),
        ParamError::InvalidName(_) => ("invalid_name", None),
        ParamError::UnknownParameter(_) => ("unknown_parameter", None),
        ParamError::UnknownField(field) => ("unknown_field", Some(field.clone())),
        ParamError::DuplicateParameter(_) => ("duplicate_parameter", None),
        ParamError::ConflictingParameters(_) => ("conflicting_parameters", None),
        ParamError::NonContiguousIndex { field, .. } => {
            ("non_contiguous_index", Some(field.clone()))
        }
        ParamError::WrongArity { field, .. } => ("wrong_arity", Some(field.clone())),
        ParamError::InvalidValue { field, .. } => ("invalid_value", Some(field.clone())),
        ParamError::NotFilterable(field) => ("not_filterable", Some(field.clone())),
        ParamError::NotSortable(field) => ("not_sortable", Some(field.clone())),
        ParamError::NotSelectable(field) => ("not_selectable", Some(field.clone())),
        ParamError::FieldAccessDenied(field) => ("field_access_denied", Some(field.clone())),
        ParamError::OperatorNotAllowed { field, .. } => {
            ("operator_not_allowed", Some(field.clone()))
        }
        ParamError::IgnoreCaseNotAllowed(field) => ("ignore_case_not_allowed", Some(field.clone())),
        ParamError::ProjectionNotAllowed => ("projection_not_allowed", None),
        ParamError::EmptyProjection => ("empty_projection", None),
        ParamError::PagingOutOfRange(_) => ("paging_out_of_range", None),
        ParamError::PagingNotAllowed => ("paging_not_allowed", None),
        ParamError::InvalidGroupExpr(_) => ("invalid_group_expression", None),
        ParamError::UndefinedGroup(_) => ("undefined_group", None),
        ParamError::UnusedGroup(_) => ("unused_group", None),
        ParamError::MixedPredicatePhase => ("mixed_predicate_phase", None),
        ParamError::UnstablePagination => ("unstable_pagination", None),
        ParamError::DistinctOrderNotProjected(field) => {
            ("distinct_order_not_projected", Some(field.clone()))
        }
        ParamError::TooComplex(_) => ("too_complex", None),
        _ => ("invalid_query", None),
    };
    ParamDiagnostic {
        status: public.status,
        code: public.code,
        reason,
        field,
    }
}

const fn error(status: u16, code: &'static str) -> WebError {
    WebError(PublicError { status, code })
}

mod frameworks;

#[cfg(test)]
use frameworks::read_body;

#[cfg(test)]
mod tests;
