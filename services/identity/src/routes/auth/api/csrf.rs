use crate::{app_state::AppState, services::CsrfPurpose};
use axum::{
    extract::State,
    http::{header, HeaderValue},
    response::{AppendHeaders, IntoResponse},
    Json,
};
use serde::{Deserialize, Serialize};
use shine_infra::{session::CheckedCurrentUser, web::extracts::ValidatedQuery};
use utoipa::{IntoParams, ToSchema};
use validator::Validate;

#[derive(Deserialize, Validate, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct CsrfQueryParams {
    /// The action the token is issued for.
    purpose: CsrfPurpose,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CsrfToken {
    token: String,
    /// Time to live of the token in seconds.
    ttl: u64,
}

/// Issue a CSRF token for the current session and the given purpose.
///
/// Endpoints that change the state of the account on a browser navigation (form post) require the token in
/// their body. It is bound to the session and the purpose, and it is valid for `ttl` seconds or until the end
/// of the session, whichever comes first.
#[utoipa::path(
    get,
    path = "/api/auth/user/csrf",
    tag = "auth",
    params(
        CsrfQueryParams
    ),
    responses(
        (status = OK, body = CsrfToken)
    )
)]
pub async fn get_csrf_token(
    State(state): State<AppState>,
    ValidatedQuery(query): ValidatedQuery<CsrfQueryParams>,
    user: CheckedCurrentUser,
) -> impl IntoResponse {
    let issued = state.csrf_service().issue(query.purpose, user.user_id, &user.key);
    (
        AppendHeaders([(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))]),
        Json(CsrfToken {
            token: issued.token,
            ttl: issued.ttl,
        }),
    )
}
