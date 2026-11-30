#[cfg(any(feature = "axum", feature = "actix-web", feature = "poem", test))]
use super::{SearchParamConfig, WebError, error};

#[cfg(any(feature = "axum", feature = "actix-web", feature = "poem", test))]
#[allow(dead_code)]
pub(super) async fn read_body<S, B, E>(
    stream: S,
    config: &SearchParamConfig,
) -> Result<Vec<u8>, WebError>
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
    use super::super::{QueryParams, SearchParamConfig, SearchParams, WebError};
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
    use super::super::{QueryParams, SearchParamConfig, SearchParams, WebError};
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
    use super::super::{QueryParams, SearchParamConfig, SearchParams, WebError};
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
