use crate::{app_state::AppState, handlers::AuthPage, models::AuthSession, routes::auth::AuthPageRequest};
use axum::extract::State;
use serde::Deserialize;
use shine_infra::web::{
    extracts::{ClientFingerprint, InputError, SiteInfo, ValidatedQuery},
    responses::ErrorResponse,
};
use url::Url;
use utoipa::IntoParams;
use validator::Validate;

#[derive(Debug, Deserialize, Validate, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct QueryParams {
    redirect_url: Option<Url>,
    error_url: Option<Url>,
    captcha: Option<String>,
}

/// Login with token using query, auth and cookie as sources.
#[utoipa::path(
    get,
    path = "/auth/guest/login",
    tag = "page",
    params(
        QueryParams
    ),
    responses(
        (status = OK, description="Register a new guest user")
    )
)]
#[allow(
    clippy::result_large_err,
    reason = "Guest registration returns a redirect or error page."
)]
pub async fn guest_login(
    State(state): State<AppState>,
    query: Result<ValidatedQuery<QueryParams>, ErrorResponse<InputError>>,
    auth_session: AuthSession,
    fingerprint: ClientFingerprint,
    site_info: SiteInfo,
) -> Result<AuthPage, AuthPage> {
    let req = AuthPageRequest::new(&state, auth_session);

    let query = req.validate_query(query)?;
    req.validate_redirect_urls(
        &[("redirectUrl", query.redirect_url.as_ref())],
        query.error_url.as_ref(),
    )?;
    req.validate_captcha(query.captcha.as_deref(), query.error_url.as_ref())
        .await?;

    tracing::debug!("New user registration flow triggered...");
    let auth_session = req.clear_auth_state().await.into_auth_session();

    state
        .guest_login_handler()
        .register_guest(
            auth_session,
            fingerprint,
            &site_info,
            query.redirect_url.as_ref(),
            query.error_url.as_ref(),
        )
        .await
}
