use crate::{
    app_state::AppState,
    handlers::{AuthPage, PageResultExt},
    models::{AuthSession, ExternalLoginCookie, ExternalLoginError},
    routes::auth::{AuthPageRequest, OIDCClient},
};
use axum::{extract::State, Extension};
use chrono::Duration;
use oauth2::{CsrfToken, PkceCodeChallenge};
use openidconnect::{
    core::{CoreAuthPrompt, CoreAuthenticationFlow},
    Nonce,
};
use serde::Deserialize;
use shine_infra::{
    crypto::random,
    web::{
        extracts::{InputError, ValidatedQuery},
        responses::ErrorResponse,
    },
};
use std::sync::Arc;
use url::Url;
use utoipa::IntoParams;
use validator::Validate;

#[derive(Deserialize, Validate, IntoParams, Debug)]
#[serde(rename_all = "camelCase")]
pub struct QueryParams {
    redirect_url: Option<Url>,
    error_url: Option<Url>,
    remember_me: Option<bool>,
    captcha: Option<String>,
}

/// Login or register a new user with the interactive flow using an OpenID Connect provider.
#[utoipa::path(
    get,
    path = "/login",
    tag = "page",
    params(
        QueryParams
    ),
    responses(
        (status = OK, description="Start the OpenID Connect interactive login flow")
    )
)]
#[allow(
    clippy::result_large_err,
    reason = "OIDC login returns a provider redirect or error page."
)]
pub async fn oidc_login(
    State(state): State<AppState>,
    Extension(client): Extension<Arc<OIDCClient>>,
    auth_session: AuthSession,
    query: Result<ValidatedQuery<QueryParams>, ErrorResponse<InputError>>,
) -> Result<AuthPage, AuthPage> {
    let req = AuthPageRequest::new(&state, auth_session);

    let query = req.validate_query(query)?;
    req.validate_redirect_urls(
        &[("redirectUrl", query.redirect_url.as_ref())],
        query.error_url.as_ref(),
    )?;
    req.validate_captcha(query.captcha.as_deref(), query.error_url.as_ref())
        .await?;

    let core_client = client
        .client()
        .await
        .map_err(|err| ExternalLoginError::OIDCDiscovery(format!("{err:#?}")))
        .or_page(&req, query.error_url.as_ref())?;

    let key = random::hex_16(state.random());
    let (pkce_code_challenge, pkce_code_verifier) = PkceCodeChallenge::new_random_sha256();
    let (authorize_url, csrf_state, nonce) = core_client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scopes(client.scopes.clone())
        .set_pkce_challenge(pkce_code_challenge)
        .set_max_age(Duration::minutes(30).to_std().unwrap())
        .add_prompt(CoreAuthPrompt::Login)
        .url();

    let response_session = state
        .credential_handler()
        .revoke_all(req.into_auth_session())
        .await
        .with_external_login(Some(ExternalLoginCookie {
            key,
            pkce_code_verifier: pkce_code_verifier.secret().to_owned(),
            csrf_state: csrf_state.secret().to_owned(),
            nonce: Some(nonce.secret().to_owned()),
            target_url: query.redirect_url,
            error_url: query.error_url,
            remember_me: query.remember_me.unwrap_or(false),
            linked_user: None,
        }));

    // 6. Return response
    assert!(response_session.user_session().is_none());
    Ok(state
        .auth_page_renderer()
        .redirect(response_session, Some(&authorize_url)))
}
