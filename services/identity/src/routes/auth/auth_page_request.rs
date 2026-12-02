use crate::{
    app_state::AppState,
    handlers::{AuthPage, AuthPageHandler},
    routes::auth::{AuthError, AuthSession},
    services::CsrfPurpose,
};
use axum::http::{header, HeaderMap};
use shine_infra::{
    session::CurrentUser,
    web::{
        extracts::{is_allowed_origin_header, InputError, ValidatedForm, ValidatedQuery},
        responses::ErrorResponse,
    },
};
use url::Url;

/// Helper for common auth page request handling patterns in authentication pages
pub struct AuthPageRequest<'a> {
    state: &'a AppState,
    auth_session: AuthSession,
}

impl<'a> AuthPageRequest<'a> {
    pub fn new(state: &'a AppState, auth_session: AuthSession) -> Self {
        Self { state, auth_session }
    }

    /// Validate query result (handles query parsing errors)
    #[allow(clippy::result_large_err)]
    pub fn validate_query<T>(&self, query: Result<ValidatedQuery<T>, ErrorResponse<InputError>>) -> Result<T, AuthPage>
    where
        T: serde::de::DeserializeOwned + validator::Validate,
    {
        query
            .map(|ValidatedQuery(query)| query)
            .map_err(|err| self.error_page(err.problem, None))
    }

    /// Validate form result (handles form parsing errors)
    #[allow(clippy::result_large_err)]
    pub fn validate_form<T>(&self, form: Result<ValidatedForm<T>, ErrorResponse<InputError>>) -> Result<T, AuthPage>
    where
        T: serde::de::DeserializeOwned + validator::Validate,
    {
        form.map(|ValidatedForm(form)| form)
            .map_err(|err| self.error_page(err.problem, None))
    }

    /// Validate the `Origin` header. The error page goes to the default error URL, a request of an unknown origin
    /// does not choose where the browser is sent.
    #[allow(clippy::result_large_err)]
    pub fn validate_origin(&self, headers: &HeaderMap) -> Result<(), AuthPage> {
        let origin = headers.get(header::ORIGIN);
        if is_allowed_origin_header(&self.state.settings().allowed_origins, origin) {
            return Ok(());
        }

        tracing::info!("Request from a not allowed origin: {origin:?}");
        Err(self.error_page(AuthError::InvalidCsrfToken, None))
    }

    /// Validate a single redirect URL against allowed patterns. A failure is reported to the `error_url`, which has
    /// to be validated already (or `None` for the default error URL).
    #[allow(clippy::result_large_err)]
    fn validate_redirect_url(
        &self,
        property: &'static str,
        redirect_url: &Url,
        error_url: Option<&Url>,
    ) -> Result<(), AuthPage> {
        use shine_infra::web::extracts::ValidationErrorEx;
        use validator::ValidationError;

        if self
            .state
            .settings()
            .allowed_redirect_urls
            .iter()
            .any(|r| r.is_match(redirect_url.as_str().as_bytes()))
        {
            Ok(())
        } else {
            let err = ValidationError::new("invalid-redirect-url")
                .with_message("Redirect URL is not allowed".into())
                .into_constraint_error(property);
            Err(self.error_page(err, error_url))
        }
    }

    /// Validate the redirect URLs of a request: the `error_url` first, then every named URL that is present. A
    /// failure is reported to the (validated) `error_url`.
    #[allow(clippy::result_large_err)]
    pub fn validate_redirect_urls(
        &self,
        urls: &[(&'static str, Option<&Url>)],
        error_url: Option<&Url>,
    ) -> Result<(), AuthPage> {
        // Validate error_url first (no error_url to report errors to)
        if let Some(error_url) = error_url {
            self.validate_redirect_url("errorUrl", error_url, None)?;
        }

        for (property, url) in urls {
            if let Some(url) = url {
                self.validate_redirect_url(property, url, error_url)?;
            }
        }

        Ok(())
    }

    /// Validate captcha
    #[allow(clippy::result_large_err)]
    pub async fn validate_captcha(&self, captcha: Option<&str>, error_url: Option<&Url>) -> Result<(), AuthPage> {
        self.state
            .captcha_validator()
            .validate(captcha)
            .await
            .map_err(|err| self.error_page(err, error_url))
    }

    /// The request has to have a user session.
    #[allow(clippy::result_large_err)]
    pub fn require_login(&self, error_url: Option<&Url>) -> Result<&CurrentUser, AuthPage> {
        self.auth_session
            .user_session()
            .ok_or_else(|| self.error_page(AuthError::LoginRequired, error_url))
    }

    /// The request has to have a user session and the CSRF token that was issued for the session and the purpose.
    #[allow(clippy::result_large_err)]
    pub fn validate_csrf(&self, purpose: CsrfPurpose, token: &str, error_url: Option<&Url>) -> Result<(), AuthPage> {
        let user = self.require_login(error_url)?;
        if self
            .state
            .csrf_service()
            .verify(purpose, user.user_id, &user.key, token)
        {
            Ok(())
        } else {
            Err(self.error_page(AuthError::InvalidCsrfToken, error_url))
        }
    }

    /// Clear auth state (revoke both access token and session)
    pub async fn clear_auth_state(mut self) -> Self {
        self.auth_session = self
            .auth_session
            .with_external_login(None)
            .revoke_access(self.state)
            .await
            .revoke_session(self.state)
            .await;
        self
    }

    pub fn auth_session(&self) -> &AuthSession {
        &self.auth_session
    }

    pub fn into_auth_session(self) -> AuthSession {
        self.auth_session
    }

    /// The page that redirects the client to the target URL (or the home page) with the session of the request.
    pub fn into_redirect_page(self, target_url: Option<&Url>) -> AuthPage {
        self.state
            .auth_page_handler()
            .redirect(self.auth_session, target_url, None)
    }

    pub fn error_page<E>(&self, error: E, error_url: Option<&Url>) -> AuthPage
    where
        E: Into<AuthError>,
    {
        self.state
            .auth_page_handler()
            .error(self.auth_session.clone(), error, error_url)
    }
}

/// Turns the error of a `Result` into an error page, to be used with `?`.
pub trait PageResultExt<T> {
    /// The error page of the request.
    #[allow(clippy::result_large_err)]
    fn or_page(self, req: &AuthPageRequest, error_url: Option<&Url>) -> Result<T, AuthPage>;

    /// The error page of a handler: the session is cloned for the page and stays usable on the success path.
    #[allow(clippy::result_large_err)]
    fn or_page_with(
        self,
        page_handler: &AuthPageHandler,
        auth_session: &AuthSession,
        error_url: Option<&Url>,
    ) -> Result<T, AuthPage>;
}

impl<T, E> PageResultExt<T> for Result<T, E>
where
    E: Into<AuthError>,
{
    fn or_page(self, req: &AuthPageRequest, error_url: Option<&Url>) -> Result<T, AuthPage> {
        self.map_err(|err| req.error_page(err, error_url))
    }

    fn or_page_with(
        self,
        page_handler: &AuthPageHandler,
        auth_session: &AuthSession,
        error_url: Option<&Url>,
    ) -> Result<T, AuthPage> {
        self.map_err(|err| page_handler.error(auth_session.clone(), err, error_url))
    }
}
