use crate::{
    app_state::AppState,
    handlers::{AuthPage, PageResultExt},
    models::AuthSession,
    routes::auth::AuthPageRequest,
};
use axum::extract::State;
use serde::Deserialize;
use shine_infra::{
    email::Email,
    language::Language,
    web::{
        extracts::{InputError, SiteInfo, ValidatedQuery},
        responses::ErrorResponse,
    },
};
use url::Url;
use utoipa::IntoParams;
use validator::Validate;

#[derive(Debug, Deserialize, Validate, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct QueryParams {
    /// The email address of the user attempting to log in.
    email: Email,
    /// Where the user lands after the login is completed with the link of the email.
    redirect_url: Option<Url>,
    /// Where the user is sent if something went wrong.
    error_url: Option<Url>,
    /// Where the user is sent once the email is on its way, to wait for the login link.
    pending_url: Url,
    /// Whether the user wants to be remembered across sessions.
    remember_me: Option<bool>,
    /// The CAPTCHA response provided by the client.
    captcha: Option<String>,
    /// The language preference of the user.
    lang: Option<Language>,
}

/// Login with token using query, auth and cookie as sources.
#[utoipa::path(
    get,
    path = "/auth/email/login",
    tag = "page",
    params(
        QueryParams
    ),
    responses(
        (status = OK, description="Start an email login flow")
    )
)]
#[allow(clippy::result_large_err, reason = "Email login returns a pending or error page.")]
pub async fn email_login(
    State(state): State<AppState>,
    query: Result<ValidatedQuery<QueryParams>, ErrorResponse<InputError>>,
    auth_session: AuthSession,
    site_info: SiteInfo,
) -> Result<AuthPage, AuthPage> {
    let req = AuthPageRequest::new(&state, auth_session);

    let query = req.validate_query(query)?;
    req.validate_redirect_urls(
        &[
            ("redirectUrl", query.redirect_url.as_ref()),
            ("pendingUrl", Some(&query.pending_url)),
        ],
        query.error_url.as_ref(),
    )?;
    req.validate_captcha(query.captcha.as_deref(), query.error_url.as_ref())
        .await?;

    tracing::debug!("Email login flow triggered...");
    let req = req.clear_auth_state().await;

    let identity = state
        .email_auth_handler()
        .send_login_email(
            &query.email,
            query.remember_me,
            query.redirect_url.as_ref(),
            &site_info,
            query.lang,
        )
        .await
        .or_page(&req, query.error_url.as_ref())?;
    tracing::info!("Email flow completed for: {}", identity.id);

    Ok(req.into_redirect_page(Some(&query.pending_url)))
}
