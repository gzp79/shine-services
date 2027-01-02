use crate::{
    app_config::AuthConfig,
    app_state::AppState,
    models::{AuthError, AuthSession, AuthenticationFailure},
};
use axum::response::{Html, IntoResponse, Response};
use shine_infra::web::responses::{Problem, ProblemConfig};
use tera::Tera;
use url::Url;

/// The answer of the authentication pages: the cookies of the session and an HTML page that redirects the client.
pub struct AuthPage {
    pub auth_session: Option<AuthSession>,
    pub html: String,
}

impl IntoResponse for AuthPage {
    fn into_response(self) -> Response {
        (self.auth_session, Html(self.html)).into_response()
    }
}

/// Renders the pages of the authentication flows: it turns a session and a target (or an error) into an `AuthPage`.
pub struct AuthPageRenderer<'a> {
    auth_config: &'a AuthConfig,
    problem_config: &'a ProblemConfig,
    tera: &'a Tera,
}

impl<'a> AuthPageRenderer<'a> {
    pub fn new(auth_config: &'a AuthConfig, problem_config: &'a ProblemConfig, tera: &'a Tera) -> Self {
        Self {
            auth_config,
            problem_config,
            tera,
        }
    }

    fn bind_app_nme(&self, context: &mut tera::Context) {
        context.insert("appName", &self.auth_config.app_name);
    }

    fn bind_timeout(&self, context: &mut tera::Context) {
        if let Some(page_redirect_time) = self.auth_config.page_redirect_time {
            context.insert("timeout", &page_redirect_time);
        } else {
            context.insert("timeout", &-1);
        }
    }

    /// The page that redirects the client to the error URL (or the default one) with the type of the error.
    pub fn error<E>(&self, auth_session: AuthSession, error: E, error_url: Option<&Url>) -> AuthPage
    where
        E: Into<AuthError>,
    {
        let problem = Problem::from(error.into());
        problem.log("Page Error");
        let problem = self.problem_config.transform(problem);

        let mut target_url = error_url.unwrap_or(&self.auth_config.error_url).to_owned();

        {
            let mut query = target_url.query_pairs_mut();
            query.append_pair("errorType", problem.ty);
        }

        self.render(auth_session, Some(&target_url), Some(&problem))
    }

    /// The page that redirects the client to the target URL (or the home page).
    pub fn redirect(&self, auth_session: AuthSession, target_url: Option<&Url>) -> AuthPage {
        self.render(auth_session, target_url, None)
    }

    fn render(&self, auth_session: AuthSession, target_url: Option<&Url>, problem: Option<&Problem>) -> AuthPage {
        let mut context = tera::Context::new();

        self.bind_timeout(&mut context);
        self.bind_app_nme(&mut context);

        context.insert("targetUrl", target_url.unwrap_or(&self.auth_config.home_url).as_str());

        let problem_json = problem
            .map(|p| serde_json::to_string_pretty(&p).unwrap())
            .unwrap_or_default();
        context.insert("problem", &problem_json);

        let html = self
            .tera
            .render("redirect.html", &context)
            .expect("Failed to generate redirect.html template");

        AuthPage {
            auth_session: Some(auth_session),
            html,
        }
    }
}

impl AppState {
    pub fn auth_page_renderer(&self) -> AuthPageRenderer<'_> {
        AuthPageRenderer::new(self.auth_config(), self.problem_config(), self.tera())
    }
}

/// Something that can produce the error page of the flow it belongs to (a request with its session).
pub trait PageErrors {
    fn error_page<E>(&self, error: E, error_url: Option<&Url>) -> AuthPage
    where
        E: Into<AuthError>;
}

/// Turns the error of a `Result` into an error page, to be used with `?`.
pub trait PageResultExt<T> {
    /// The error page of the request.
    #[allow(
        clippy::result_large_err,
        reason = "Request errors become response pages for propagation."
    )]
    fn or_page(self, req: &impl PageErrors, error_url: Option<&Url>) -> Result<T, AuthPage>;

    /// The error page of a handler: the session is cloned for the page and stays usable on the success path.
    #[allow(
        clippy::result_large_err,
        reason = "Handler errors carry the session in a response page."
    )]
    fn or_page_with(
        self,
        page_renderer: &AuthPageRenderer,
        auth_session: &AuthSession,
        error_url: Option<&Url>,
    ) -> Result<T, AuthPage>;
}

impl<T, E> PageResultExt<T> for Result<T, E>
where
    E: Into<AuthError>,
{
    #[allow(
        clippy::result_large_err,
        reason = "Request errors become response pages for propagation."
    )]
    fn or_page(self, req: &impl PageErrors, error_url: Option<&Url>) -> Result<T, AuthPage> {
        self.map_err(|err| req.error_page(err, error_url))
    }

    #[allow(
        clippy::result_large_err,
        reason = "Handler errors carry the session in a response page."
    )]
    fn or_page_with(
        self,
        page_renderer: &AuthPageRenderer,
        auth_session: &AuthSession,
        error_url: Option<&Url>,
    ) -> Result<T, AuthPage> {
        self.map_err(|err| page_renderer.error(auth_session.clone(), err, error_url))
    }
}

/// Turns the failure of an authentication or credential flow into an error page, to be used with `?`. The page
/// carries the session the failure comes with, it is the state the client has to be answered with.
pub trait FailureResultExt<T> {
    #[allow(
        clippy::result_large_err,
        reason = "Authentication failures become pages with their session."
    )]
    fn or_failure_page(self, page_renderer: &AuthPageRenderer, error_url: Option<&Url>) -> Result<T, AuthPage>;
}

impl<T> FailureResultExt<T> for Result<T, AuthenticationFailure> {
    #[allow(
        clippy::result_large_err,
        reason = "Authentication failures become pages with their session."
    )]
    fn or_failure_page(self, page_renderer: &AuthPageRenderer, error_url: Option<&Url>) -> Result<T, AuthPage> {
        self.map_err(|failure| page_renderer.error(failure.auth_session, failure.error, error_url))
    }
}
