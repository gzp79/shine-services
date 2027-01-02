use crate::{
    app_state::AppState,
    handlers::{
        credential_handler::{CredentialHandler, TokenIssuance},
        AuthPage, AuthPageRenderer, FailureResultExt, PageResultExt,
    },
    models::AuthSession,
    repositories::{
        identity::{pg::PgIdentityDb, IdentityDb},
        session::{redis::RedisSessionDb, SessionDb},
    },
    services::UserService,
};
use shine_infra::web::extracts::{ClientFingerprint, SiteInfo};
use url::Url;

/// Handler for guest user registration
///
/// Orchestrates new guest user creation, access token generation, and session setup.
pub struct GuestLoginHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    page_renderer: AuthPageRenderer<'a>,
    credential_handler: CredentialHandler<'a, IDB, SDB>,
    user_service: &'a UserService<IDB>,
}

impl<'a, IDB, SDB> GuestLoginHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    pub fn new(
        page_renderer: AuthPageRenderer<'a>,
        credential_handler: CredentialHandler<'a, IDB, SDB>,
        user_service: &'a UserService<IDB>,
    ) -> Self {
        Self {
            page_renderer,
            credential_handler,
            user_service,
        }
    }

    /// Register a new guest user and establish a session.
    ///
    /// Creates the user then delegates token minting and session setup to
    /// `CredentialHandler`. The auth_session must already have its prior state
    /// cleared by the caller.
    #[tracing::instrument(level = "debug", skip_all)]
    #[allow(
        clippy::result_large_err,
        reason = "Guest registration returns a page with the issued credentials."
    )]
    pub async fn register_guest(
        &self,
        auth_session: AuthSession,
        fingerprint: ClientFingerprint,
        site_info: &SiteInfo,
        redirect_url: Option<&Url>,
        error_url: Option<&Url>,
    ) -> Result<AuthPage, AuthPage> {
        let identity = self.user_service.create_with_retry(None, None).await.or_page_with(
            &self.page_renderer,
            &auth_session,
            error_url,
        )?;
        tracing::info!("Guest user {} registered", identity.id);
        tracing::trace!("New guest user created: {identity:#?}");

        let auth_session = self
            .credential_handler
            .issue(identity, TokenIssuance::Create, auth_session, &fingerprint, site_info)
            .await
            .or_failure_page(&self.page_renderer, error_url)?;
        Ok(self.page_renderer.redirect(auth_session, redirect_url))
    }
}

impl AppState {
    pub fn guest_login_handler(&self) -> GuestLoginHandler<'_, PgIdentityDb, RedisSessionDb> {
        GuestLoginHandler::new(
            self.auth_page_renderer(),
            self.credential_handler(),
            self.user_service(),
        )
    }
}
