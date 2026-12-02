use crate::{
    app_state::AppState,
    handlers::AuthPage,
    routes::auth::{
        AuthPageRequest, AuthSession, ExternalLoginCookie, ExternalLoginError, OIDCClient, OIDCUserInfoExtractor,
        PageResultExt,
    },
};
use axum::{extract::State, Extension};
use oauth2::{AuthorizationCode, PkceCodeVerifier};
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

/// Process the authentication redirect from the OpenID Connect provider.
#[utoipa::path(
    get,
    path = "/auth",
    tag = "page",
    params(
        QueryParams
    ),
    responses(
        (status = OK, description="Complete the OenID Connect login flow")
    )
)]
pub async fn oidc_auth(
    State(state): State<AppState>,
    Extension(client): Extension<Arc<OIDCClient>>,
    auth_session: AuthSession,
    fingerprint: ClientFingerprint,
    site_info: SiteInfo,
    query: Result<ValidatedQuery<QueryParams>, ErrorResponse<InputError>>,
) -> Result<AuthPage, AuthPage> {
    let ExternalLoginCookie {
        pkce_code_verifier,
        csrf_state,
        nonce,
        target_url: redirect_url,
        error_url,
        remember_me,
        linked_user,
        ..
    } = match auth_session.external_login() {
        Some(external_login_cookie) => external_login_cookie.clone(),
        None => {
            return Err(state.auth_page_handler().error(
                auth_session,
                ExternalLoginError::MissingExternalLoginCookie,
                None,
            ))
        }
    };
    let auth_session = auth_session.with_external_login(None);

    let req = AuthPageRequest::new(&state, auth_session);

    let query = req.validate_query(query)?;
    req.validate_redirect_urls(&[("redirectUrl", redirect_url.as_ref())], error_url.as_ref())?;

    let auth_code = AuthorizationCode::new(query.code);
    let auth_csrf_state = query.state;

    let core_client = client
        .client()
        .await
        .map_err(|err| ExternalLoginError::OIDCDiscovery(format!("{err}")))
        .or_page(&req, error_url.as_ref())?;

    let nonce = nonce
        .ok_or(ExternalLoginError::MissingNonce)
        .or_page(&req, error_url.as_ref())?;

    // Check for Cross Site Request Forgery
    if csrf_state != auth_csrf_state {
        tracing::trace!("CSRF test failed: [{csrf_state}], [{auth_csrf_state}]");
        return Err(req.error_page(ExternalLoginError::InvalidCSRF, error_url.as_ref()));
    }

    // Exchange the code with a token.
    let exchange_request = core_client
        .exchange_code(auth_code)
        .map_err(|err| ExternalLoginError::TokenExchangeFailed(format!("{err:#?}")))
        .or_page(&req, error_url.as_ref())?;
    let token = exchange_request
        .set_pkce_verifier(PkceCodeVerifier::new(pkce_code_verifier))
        .request_async(&client.reqwest_client())
        .await
        .map_err(|err| ExternalLoginError::TokenExchangeFailed(format!("{err:#?}")))
        .or_page(&req, error_url.as_ref())?;

    let external_user = core_client
        .get_external_user_info(client.provider.clone(), &token, nonce)
        .or_page(&req, error_url.as_ref())?;

    // 6. Return response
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
