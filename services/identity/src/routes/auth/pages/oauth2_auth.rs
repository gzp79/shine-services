use crate::{
    app_state::AppState,
    handlers::{AuthPage, PageResultExt},
    models::{AuthSession, ExternalLoginCookie, ExternalLoginError},
    routes::auth::{AuthPageRequest, OAuth2Client},
};
use axum::{extract::State, Extension};
use oauth2::{AuthorizationCode, PkceCodeVerifier, TokenResponse};
use serde::Deserialize;
use shine_infra::web::{
    extracts::{ClientFingerprint, InputError, SiteInfo, ValidatedQuery},
    responses::ErrorResponse,
};
use std::sync::Arc;
use utoipa::IntoParams;
use validator::Validate;

#[derive(Deserialize, Validate, IntoParams, Debug)]
#[serde(rename_all = "camelCase")]
pub struct QueryParams {
    code: String,
    state: String,
}

/// Process the authentication redirect from the OAuth2 provider.
#[utoipa::path(
    get,
    path = "/auth",
    tag = "page",
    params(
        QueryParams
    ),
    responses(
        (status = OK, description="Complete the OAuth2 login flow")
    )
)]
#[allow(
    clippy::result_large_err,
    reason = "OAuth2 completion returns a redirect or error page."
)]
pub async fn oauth2_auth(
    State(state): State<AppState>,
    Extension(client): Extension<Arc<OAuth2Client>>,
    auth_session: AuthSession,
    fingerprint: ClientFingerprint,
    site_info: SiteInfo,
    query: Result<ValidatedQuery<QueryParams>, ErrorResponse<InputError>>,
) -> Result<AuthPage, AuthPage> {
    let ExternalLoginCookie {
        pkce_code_verifier,
        csrf_state,
        target_url: redirect_url,
        error_url,
        remember_me,
        linked_user,
        ..
    } = auth_session
        .external_login()
        .cloned()
        .ok_or(ExternalLoginError::MissingExternalLoginCookie)
        .or_page_with(&state.auth_page_renderer(), &auth_session, None)?;
    let auth_session = auth_session.with_external_login(None);

    let req = AuthPageRequest::new(&state, auth_session);
    let query = req.validate_query(query)?;
    req.validate_redirect_urls(&[("redirectUrl", redirect_url.as_ref())], error_url.as_ref())?;

    let auth_code = AuthorizationCode::new(query.code);
    let auth_csrf_state = query.state;

    // Check for Cross Site Request Forgery
    if csrf_state != auth_csrf_state {
        tracing::trace!("CSRF test failed: [{csrf_state}], [{auth_csrf_state}]");
        return Err(req.error_page(ExternalLoginError::InvalidCSRF, error_url.as_ref()));
    }

    // Exchange the code with a token.
    let token = client
        .client
        .exchange_code(auth_code)
        .set_pkce_verifier(PkceCodeVerifier::new(pkce_code_verifier))
        .request_async(&client.reqwest_client())
        .await
        .map_err(|err| ExternalLoginError::TokenExchangeFailed(format!("{err:#?}")))
        .or_page(&req, error_url.as_ref())?;

    let external_user = client
        .get_external_user_info(
            &state.auth_config().app_name,
            client.user_info_url.url().clone(),
            &client.provider,
            token.access_token().secret(),
            &client.user_info_mapping,
            &client.extensions,
        )
        .await
        .map_err(|err| ExternalLoginError::FailedExternalUserInfo(format!("{err:?}")))
        .or_page(&req, error_url.as_ref())?;

    if linked_user.is_some() {
        state
            .external_login_handler()
            .complete_external_link(
                req.into_auth_session(),
                &external_user,
                redirect_url.as_ref(),
                error_url.as_ref(),
            )
            .await
    } else {
        state
            .external_login_handler()
            .complete_external_login(
                req.into_auth_session(),
                fingerprint,
                &site_info,
                &external_user,
                redirect_url.as_ref(),
                error_url.as_ref(),
                remember_me,
            )
            .await
    }
}
