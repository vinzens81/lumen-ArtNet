//! Translates application errors into HTTP responses (RFC 9457 problem details).

use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use lumen_application::AppError;

/// Setup is locked for this client; it has to enter the PIN first.
pub const LOCKED: &str = "Setup is locked – enter the PIN to make changes";

#[derive(Debug)]
pub struct ApiError(pub AppError);

impl From<AppError> for ApiError {
    fn from(e: AppError) -> Self {
        Self(e)
    }
}

impl From<lumen_domain::DomainError> for ApiError {
    fn from(e: lumen_domain::DomainError) -> Self {
        Self(e.into())
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// A problem response: `{type, title, status, detail}` plus extra properties.
pub fn problem(status: StatusCode, detail: &str, extra: Option<Value>) -> Response {
    let mut body = json!({
        "type": "about:blank",
        "title": status.canonical_reason().unwrap_or(""),
        "status": status.as_u16(),
        "detail": detail,
    });
    if let (Some(Value::Object(extra)), Value::Object(map)) = (extra, &mut body) {
        map.extend(extra);
    }
    let mut response = (status, axum::Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/problem+json"));
    response
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self.0 {
            AppError::Invalid(errors) => {
                problem(StatusCode::BAD_REQUEST, "Invalid input", Some(json!({ "errors": errors })))
            }
            AppError::NotFound(message) => problem(StatusCode::NOT_FOUND, &message, None),
            AppError::Conflict(message) => problem(StatusCode::CONFLICT, &message, None),
            AppError::Locked(message) => problem(StatusCode::FORBIDDEN, &message, Some(json!({ "locked": true }))),
            AppError::Internal(message) => {
                log::error!("Request failed: {message}");
                problem(StatusCode::INTERNAL_SERVER_ERROR, "Internal error", None)
            }
        }
    }
}

/// A JSON request body; a body that cannot be read is answered like invalid input.
pub struct Body<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        match axum::Json::<T>::from_request(request, state).await {
            Ok(axum::Json(value)) => Ok(Body(value)),
            Err(rejection) => Err(ApiError(AppError::Invalid(vec![describe(&rejection)]))),
        }
    }
}

fn describe(rejection: &JsonRejection) -> String {
    match rejection {
        JsonRejection::JsonDataError(e) => format!("Request body does not fit: {}", e.body_text()),
        JsonRejection::JsonSyntaxError(e) => format!("Request body is not valid JSON: {}", e.body_text()),
        JsonRejection::MissingJsonContentType(_) => "Request body must be JSON (Content-Type: application/json)".into(),
        other => other.body_text(),
    }
}

/// Shorthand for a 400 with one message.
pub fn invalid(message: impl Into<String>) -> ApiError {
    ApiError(AppError::invalid(message))
}
