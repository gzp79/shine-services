use crate::{
    app_state::AppState,
    handlers::{
        credential_handler::{CredentialHandler, TokenIssuance},
        AuthPage, AuthPageRenderer, FailureResultExt, PageResultExt,
    },
    models::{AuthError, AuthSession, CreateUserError, ExternalUserInfo, IdentityError},
    repositories::{
        identity::{pg::PgIdentityDb, IdentityDb},
        session::{redis::RedisSessionDb, SessionDb},
    },
    services::{LinkService, UserService},
};
use shine_infra::web::extracts::{ClientFingerprint, SiteInfo};
use url::Url;

/// Handler for external authentication operations (OAuth2/OIDC)
///
/// Orchestrates external login and link flows
pub struct ExternalLoginHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    page_renderer: AuthPageRenderer<'a>,
    credential_handler: CredentialHandler<'a, IDB, SDB>,
    user_service: &'a UserService<IDB>,
    link_service: &'a LinkService<IDB>,
}

impl<'a, IDB, SDB> ExternalLoginHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    /// Create a new external login handler
    pub fn new(
        page_renderer: AuthPageRenderer<'a>,
        credential_handler: CredentialHandler<'a, IDB, SDB>,
        user_service: &'a UserService<IDB>,
        link_service: &'a LinkService<IDB>,
    ) -> Self {
        Self {
            page_renderer,
            credential_handler,
            user_service,
            link_service,
        }
    }

    /// Complete external link flow
    ///
    /// Links an external provider account to an existing authenticated user.
    /// Expects user_session to be present in auth_session.
    #[tracing::instrument(level = "debug", skip_all)]
    #[allow(
        clippy::result_large_err,
        reason = "External linking returns a redirect or error page."
    )]
    pub async fn complete_external_link(
        &self,
        auth_session: AuthSession,
        external_user: &ExternalUserInfo,
        redirect_url: Option<&Url>,
        error_url: Option<&Url>,
    ) -> Result<AuthPage, AuthPage> {
        tracing::trace!("Completing external link for user: {external_user:#?}");
        assert!(auth_session.user_session().is_some());

        let user = auth_session.user_session().unwrap();
        self.link_service
            .add_external_link(user.user_id, external_user)
            .await
            .map_err(|err| match err {
                IdentityError::ExternalIdConflict => AuthError::ProviderAlreadyUsed,
                err => err.into(),
            })
            .or_page_with(&self.page_renderer, &auth_session, error_url)?;

        tracing::info!("User {} linked to provider {}", user.user_id, external_user.provider);
        tracing::trace!(
            "User {} linked to: {}({})",
            user.user_id,
            external_user.provider,
            external_user.provider_id
        );
        let response_session = auth_session.with_external_login(None);
        assert!(response_session.user_session().is_some());
        Ok(self.page_renderer.redirect(response_session, redirect_url))
    }

    /// Complete external login flow
    ///
    /// Handles both registration (new user) and login (existing linked user).
    /// Creates access token if create_token is true, and establishes user session.
    #[tracing::instrument(level = "debug", skip_all)]
    #[allow(
        clippy::result_large_err,
        reason = "External login returns a page with the issued credentials."
    )]
    pub async fn complete_external_login(
        &self,
        auth_session: AuthSession,
        fingerprint: ClientFingerprint,
        site_info: &SiteInfo,
        external_user: &ExternalUserInfo,
        redirect_url: Option<&Url>,
        error_url: Option<&Url>,
        create_token: bool,
    ) -> Result<AuthPage, AuthPage> {
        tracing::trace!("Completing external login for user: {external_user:#?}");
        assert!(auth_session.user_session().is_none());
        assert!(auth_session.access().is_none());

        tracing::debug!("Checking if this is a login or registration...");
        let existing = self
            .link_service
            .find_by_external_link(external_user.provider.as_str(), external_user.provider_id.as_str())
            .await
            .or_page_with(&self.page_renderer, &auth_session, error_url)?;
        let identity = match existing {
            // Found an existing (linked) account
            Some(identity) => {
                tracing::info!("User {} logged in via {}", identity.id, external_user.provider);
                identity
            }
            // Create a new (linked) user
            None => {
                let identity = self
                    .user_service
                    .create_linked_user(external_user.name.as_deref(), external_user)
                    .await
                    .map_err(|err| match err {
                        CreateUserError::IdentityError(IdentityError::EmailConflict) => AuthError::EmailAlreadyUsed,
                        err => err.into(),
                    })
                    .or_page_with(&self.page_renderer, &auth_session, error_url)?;
                tracing::info!("User {} registered via {}", identity.id, external_user.provider);
                identity
            }
        };

        let issuance = if create_token {
            TokenIssuance::Create
        } else {
            TokenIssuance::Skip
        };
        let auth_session = self
            .credential_handler
            .issue(
                identity,
                issuance,
                auth_session.with_external_login(None),
                &fingerprint,
                site_info,
            )
            .await
            .or_failure_page(&self.page_renderer, error_url)?;
        Ok(self.page_renderer.redirect(auth_session, redirect_url))
    }
}

impl AppState {
    pub fn external_login_handler(&self) -> ExternalLoginHandler<'_, PgIdentityDb, RedisSessionDb> {
        ExternalLoginHandler::new(
            self.auth_page_renderer(),
            self.credential_handler(),
            self.user_service(),
            self.link_service(),
        )
    }
}
