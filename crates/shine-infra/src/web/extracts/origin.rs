use crate::web::responses::{ErrorResponse, Problem, ProblemConfig};
use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
    Extension, RequestPartsExt,
};
use reqwest::StatusCode;
use thiserror::Error as ThisError;

#[derive(Debug, ThisError)]
pub enum OriginError {
    #[error("Missing origin")]
    MissingOrigin,
}

impl From<OriginError> for Problem {
    fn from(err: OriginError) -> Self {
        match err {
            OriginError::MissingOrigin => Problem::new(StatusCode::BAD_REQUEST, "missing_origin"),
        }
    }
}

/// Effective request origin extracted from the Origin header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin(pub String);

impl Origin {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<S> FromRequestParts<S> for Origin
where
    S: Send + Sync,
{
    type Rejection = ErrorResponse<OriginError>;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let Extension(problem_config) = parts
            .extract::<Extension<ProblemConfig>>()
            .await
            .expect("Missing ProblemConfig extension");

        let origin = parts
            .headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| ErrorResponse::new(&problem_config, OriginError::MissingOrigin))?;

        Ok(Self(origin.to_string()))
    }
}

/// Check the `Origin` header of a request that does not go through the CORS layer, like a form post of a browser.
///
/// A browser sends the header on every cross-origin `POST`, so a present header must match one of the allowed
/// origins (an opaque `null` origin or a header that is not valid text never does). A missing header is
/// accepted: it is not a cross-origin browser request, and such a request is protected by other means (CSRF token).
pub fn is_allowed_origin_header(allowed_origins: &[regex::bytes::Regex], origin: Option<&header::HeaderValue>) -> bool {
    match origin {
        None => true,
        Some(origin) => allowed_origins.iter().any(|r| r.is_match(origin.as_bytes())),
    }
}
