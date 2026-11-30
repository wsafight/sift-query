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

#[cfg(any(feature = "axum", feature = "actix-web", feature = "poem", test))]
#[allow(dead_code)]
async fn read_body<S, B, E>(stream: S, config: &SearchParamConfig) -> Result<Vec<u8>, WebError>
where
    S: futures_core::Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
{
    use futures_util::StreamExt;
    tokio::time::timeout(config.body_timeout, async {
        futures_util::pin_mut!(stream);
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| error(400, "invalid_query_body"))?;
            let chunk = chunk.as_ref();
            if chunk.len()
                > config
                    .limits
                    .max_raw_query_bytes
                    .saturating_sub(bytes.len())
            {
                return Err(error(413, "query_body_too_large"));
            }
            bytes.extend_from_slice(chunk);
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| error(408, "query_body_timeout"))?
}

#[cfg(feature = "axum")]
mod axum_impl {
    use super::{QueryParams, SearchParamConfig, SearchParams, WebError};
    use axum::{
        extract::{FromRequest, FromRequestParts, Request},
        http::{StatusCode, request::Parts},
        response::{IntoResponse, Response},
    };

    impl<S: Send + Sync> FromRequest<S> for SearchParams {
        type Rejection = WebError;
        async fn from_request(request: Request, _: &S) -> Result<Self, Self::Rejection> {
            let (parts, body) = request.into_parts();
            let config = parts
                .extensions
                .get::<SearchParamConfig>()
                .cloned()
                .unwrap_or_default();
            let method = parts.method.as_str();
            let query = parts.uri.query();
            let content_type = parts
                .headers
                .get("content-type")
                .and_then(|value| value.to_str().ok());
            Self::validate_request(method, query, content_type)?;
            let body = if method == "POST" {
                super::read_body(body.into_data_stream(), &config).await?
            } else {
                Vec::new()
            };
            Self::parse_request(method, query, content_type, &body, &config.limits)
        }
    }

    impl<S: Send + Sync> FromRequestParts<S> for QueryParams {
        type Rejection = WebError;
        fn from_request_parts(
            parts: &mut Parts,
            _: &S,
        ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
            std::future::ready(Self::parse(parts.uri.query()).map_err(WebError::from))
        }
    }

    impl IntoResponse for WebError {
        fn into_response(self) -> Response {
            (
                StatusCode::from_u16(self.0.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                [("content-type", "application/json")],
                self.0.body(),
            )
                .into_response()
        }
    }
}

#[cfg(feature = "actix-web")]
mod actix_impl {
    use super::{QueryParams, SearchParamConfig, SearchParams, WebError};
    use actix_web::{
        FromRequest, HttpRequest, HttpResponse, ResponseError, dev::Payload, http::StatusCode,
    };

    impl FromRequest for SearchParams {
        type Error = WebError;
        type Future =
            std::pin::Pin<Box<dyn std::future::Future<Output = Result<Self, Self::Error>>>>;
        fn from_request(request: &HttpRequest, payload: &mut Payload) -> Self::Future {
            let config = request
                .app_data::<SearchParamConfig>()
                .cloned()
                .unwrap_or_default();
            let request = request.clone();
            let payload = payload.take();
            Box::pin(async move {
                let method = request.method().as_str();
                let query = request.uri().query();
                let content_type = request
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok());
                Self::validate_request(method, query, content_type)?;
                let body = if method == "POST" {
                    super::read_body(payload, &config).await?
                } else {
                    Vec::new()
                };
                Self::parse_request(method, query, content_type, &body, &config.limits)
            })
        }
    }
    impl FromRequest for QueryParams {
        type Error = WebError;
        type Future = std::future::Ready<Result<Self, Self::Error>>;
        fn from_request(request: &HttpRequest, _: &mut Payload) -> Self::Future {
            std::future::ready(Self::parse(Some(request.query_string())).map_err(WebError::from))
        }
    }
    impl ResponseError for WebError {
        fn status_code(&self) -> StatusCode {
            StatusCode::from_u16(self.0.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
        }
        fn error_response(&self) -> HttpResponse {
            HttpResponse::build(self.status_code())
                .content_type("application/json")
                .body(self.0.body())
        }
    }
}

#[cfg(feature = "poem")]
mod poem_impl {
    use super::{QueryParams, SearchParamConfig, SearchParams, WebError};
    use poem::{FromRequest, IntoResponse, Request, RequestBody, Response, http::StatusCode};

    impl<'a> FromRequest<'a> for SearchParams {
        async fn from_request(request: &'a Request, body: &mut RequestBody) -> poem::Result<Self> {
            let config = request
                .data::<SearchParamConfig>()
                .cloned()
                .unwrap_or_default();
            let method = request.method().as_str();
            let query = request.uri().query();
            let content_type = request.content_type();
            Self::validate_request(method, query, content_type)?;
            let body = if method == "POST" {
                super::read_body(body.take()?.into_bytes_stream(), &config).await?
            } else {
                Vec::new()
            };
            Ok(Self::parse_request(
                method,
                query,
                content_type,
                &body,
                &config.limits,
            )?)
        }
    }
    impl<'a> FromRequest<'a> for QueryParams {
        fn from_request(
            request: &'a Request,
            _: &mut RequestBody,
        ) -> impl std::future::Future<Output = poem::Result<Self>> + Send {
            std::future::ready(
                Self::parse(request.uri().query()).map_err(|error| {
                    poem::Error::from_response(WebError::from(error).into_response())
                }),
            )
        }
    }
    impl IntoResponse for WebError {
        fn into_response(self) -> Response {
            Response::builder()
                .status(
                    StatusCode::from_u16(self.0.status)
                        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                )
                .content_type("application/json")
                .body(self.0.body())
        }
    }
    impl From<WebError> for poem::Error {
        fn from(error: WebError) -> Self {
            Self::from_response(error.into_response())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_transport_rules_preserve_ordered_parameters() {
        let limits = QueryLimits::default();
        let get =
            SearchParams::parse_request("GET", Some("id=1&id=2"), None, &[], &limits).unwrap();
        assert_eq!(get.raw().entries().len(), 2);
        let post = SearchParams::parse_request(
            "POST",
            None,
            Some("application/x-www-form-urlencoded; charset=utf-8"),
            b"id=3",
            &limits,
        )
        .unwrap();
        assert_eq!(post.raw().entries().len(), 1);
        assert_eq!(
            SearchParams::parse_request(
                "POST",
                Some("id=1"),
                Some("application/x-www-form-urlencoded"),
                b"",
                &limits
            )
            .unwrap_err()
            .0
            .code,
            "conflicting_query_body"
        );
    }

    #[test]
    fn public_errors_are_low_sensitivity() {
        let error = SearchError::ScanLimitExceeded { max_rows: 4 };
        assert_eq!(public_error(&error).code, "scan_limit_exceeded");
        assert!(!WebError::from(error).0.body().contains('4'));
        let label_timeout = SearchError::Extension(crate::ExtensionError::LabelTimeout);
        let mapped = public_error(&label_timeout);
        assert_eq!(mapped.status, 504);
        assert_eq!(mapped.code, "query_timeout");
        let queue_full = SearchError::ScanQueueFull;
        let mapped = public_error(&queue_full);
        assert_eq!(mapped.status, 503);
        assert_eq!(mapped.code, "service_unavailable");
        let diagnostic = public_error_diagnostic(&SearchError::Param(ParamError::InvalidValue {
            field: "age".to_owned(),
            reason: "secret raw value 12345".to_owned(),
        }));
        assert_eq!(diagnostic.status, 400);
        assert_eq!(diagnostic.code, "invalid_query");
        assert_eq!(diagnostic.reason, "invalid_value");
        assert_eq!(diagnostic.field.as_deref(), Some("age"));
    }

    #[tokio::test]
    async fn chunked_bodies_are_bounded_and_pending_readers_expire() {
        let config = SearchParamConfig::default()
            .with_limits(QueryLimits::default().with_max_raw_query_bytes(3))
            .with_body_timeout(Duration::from_millis(5));
        let chunks =
            futures_util::stream::iter([Ok::<_, ()>(b"id".as_slice()), Ok(b"=1".as_slice())]);
        assert_eq!(
            read_body(chunks, &config).await.unwrap_err().0.code,
            "query_body_too_large"
        );
        let pending = futures_util::stream::pending::<Result<Vec<u8>, ()>>();
        assert_eq!(
            read_body(pending, &config).await.unwrap_err().0.code,
            "query_body_timeout"
        );
    }
}
