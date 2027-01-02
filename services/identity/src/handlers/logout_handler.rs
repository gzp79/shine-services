use crate::{
    app_state::AppState,
    handlers::{AuthPage, AuthPageRenderer, PageResultExt},
    models::{AuthSession, TokenKind},
    repositories::{
        identity::{pg::PgIdentityDb, IdentityDb},
        session::{redis::RedisSessionDb, SessionDb},
    },
    services::{SessionService, TokenService},
};
use url::Url;

/// Handler for user logout
///
/// Orchestrates token revocation and session removal on logout.
pub struct LogoutHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    page_renderer: AuthPageRenderer<'a>,
    token_service: &'a TokenService<IDB>,
    session_service: &'a SessionService<SDB>,
}

impl<'a, IDB, SDB> LogoutHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    pub fn new(
        page_renderer: AuthPageRenderer<'a>,
        token_service: &'a TokenService<IDB>,
        session_service: &'a SessionService<SDB>,
    ) -> Self {
        Self {
            page_renderer,
            token_service,
            session_service,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    #[allow(
        clippy::result_large_err,
        reason = "Logout returns a page with the resulting session cookies."
    )]
    pub async fn logout(
        &self,
        auth_session: AuthSession,
        terminate_all: bool,
        redirect_url: Option<&Url>,
        error_url: Option<&Url>,
    ) -> Result<AuthPage, AuthPage> {
        if let Some((user_id, session_key)) = auth_session.user_session().map(|u| (u.user_id, u.key)) {
            match terminate_all {
                true => {
                    tracing::debug!("Removing all the (non-api-key) tokens for user {user_id}");
                    //remove all non-api-key tokens
                    self.token_service
                        .delete_all_by_user(
                            user_id,
                            &[TokenKind::Access, TokenKind::SingleAccess, TokenKind::EmailAccess],
                        )
                        .await
                        .or_page_with(&self.page_renderer, &auth_session, error_url)?;

                    tracing::debug!("Removing all the session for user {user_id}");
                    if let Err(err) = self.session_service.remove_all(user_id).await {
                        tracing::warn!("Failed to clear all sessions for user {user_id}: {err:?}");
                    }
                }
                false => {
                    tracing::debug!("Removing remember me token for user, if cookie is present {user_id}");
                    if let Some(token) = auth_session.access().map(|t| t.key.clone()) {
                        tracing::debug!("Removing token for user {user_id}");
                        self.token_service
                            .delete(TokenKind::Access, &token)
                            .await
                            .or_page_with(&self.page_renderer, &auth_session, error_url)?;
                    }

                    tracing::debug!("Removing session for user {user_id}");
                    if let Err(err) = self.session_service.remove(user_id, &session_key).await {
                        tracing::warn!("Failed to clear session for user {user_id}: {err:?}");
                    }
                }
            };
            tracing::info!("User {user_id} logged out (terminate_all: {terminate_all})");
        }

        let response_session = auth_session.cleared();
        Ok(self.page_renderer.redirect(response_session, redirect_url))
    }
}

impl AppState {
    pub fn logout_handler(&self) -> LogoutHandler<'_, PgIdentityDb, RedisSessionDb> {
        LogoutHandler::new(self.auth_page_renderer(), self.token_service(), self.session_service())
    }
}
