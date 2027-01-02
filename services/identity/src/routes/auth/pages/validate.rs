use crate::{app_state::AppState, handlers::AuthPage, models::AuthSession, routes::auth::AuthPageRequest};
use axum::extract::State;
use serde::Deserialize;
use shine_infra::web::{
    extracts::{InputError, ValidatedQuery},
    responses::ErrorResponse,
};
use url::Url;
use utoipa::IntoParams;
use validator::Validate;

#[derive(Deserialize, Validate, IntoParams, Debug)]
#[serde(rename_all = "camelCase")]
pub struct QueryParams {
    #[param(value_type=Option<String>)]
    redirect_url: Option<Url>,
    #[param(value_type=Option<String>)]
    error_url: Option<Url>,
}

#[utoipa::path(
    get,
    path = "/auth/validate",
    tag = "page",
    params(
        QueryParams
    ),
    responses(
        (status = OK, description="Html page to validate cookie consistency. It removes all the invalid cookies and redirect user to the given page")
    )
)]
#[allow(
    clippy::result_large_err,
    reason = "Cookie validation returns a redirect or error page."
)]
pub async fn validate(
    State(state): State<AppState>,
    auth_session: AuthSession,
    query: Result<ValidatedQuery<QueryParams>, ErrorResponse<InputError>>,
) -> Result<AuthPage, AuthPage> {
    let req = AuthPageRequest::new(&state, auth_session);

    let query = req.validate_query(query)?;
    req.validate_redirect_urls(
        &[("redirectUrl", query.redirect_url.as_ref())],
        query.error_url.as_ref(),
    )?;

    Ok(state
        .auth_page_renderer()
        .redirect(req.into_auth_session(), query.redirect_url.as_ref()))
}
