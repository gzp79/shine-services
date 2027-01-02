use crate::{
    app_state::AppState,
    handlers::{AuthPage, AuthPageRenderer, PageResultExt},
    models::{AuthError, AuthSession, IdentityError},
    repositories::{
        identity::{pg::PgIdentityDb, IdentityDb},
        session::{redis::RedisSessionDb, SessionDb},
    },
    services::{SessionService, UserService},
};
use chrono::{DateTime, Utc};
use url::Url;

pub struct PurgeGuestsResult {
    pub deleted: usize,
    pub has_more: bool,
}

/// Handler for user account deletion
///
/// Orchestrates session validation, user deletion, and session cleanup.
pub struct DeleteUserHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    page_renderer: AuthPageRenderer<'a>,
    user_service: &'a UserService<IDB>,
    session_service: &'a SessionService<SDB>,
}

impl<'a, IDB, SDB> DeleteUserHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    pub fn new(
        page_renderer: AuthPageRenderer<'a>,
        user_service: &'a UserService<IDB>,
        session_service: &'a SessionService<SDB>,
    ) -> Self {
        Self {
            page_renderer,
            user_service,
            session_service,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    #[allow(
        clippy::result_large_err,
        reason = "Deletion returns a page with the resulting session cookies."
    )]
    pub async fn delete_user(
        &self,
        auth_session: AuthSession,
        redirect_url: Option<&Url>,
        error_url: Option<&Url>,
    ) -> Result<AuthPage, AuthPage> {
        // the route has checked the login, the CSRF token and the confirmation of the user
        let (user_id, session_key) = auth_session
            .user_session()
            .map(|u| (u.user_id, u.key))
            .ok_or(AuthError::LoginRequired)
            .or_page_with(&self.page_renderer, &auth_session, error_url)?;

        // validate session as this is a very risky operation
        self.session_service
            .find(user_id, &session_key)
            .await
            .or_page_with(&self.page_renderer, &auth_session, error_url)?
            .ok_or(AuthError::SessionExpired)
            .or_page_with(&self.page_renderer, &auth_session, error_url)?;

        self.user_service
            .delete(user_id)
            .await
            .or_page_with(&self.page_renderer, &auth_session, error_url)?;
        tracing::info!("User {user_id} deleted");

        // End of validations, from this point
        //  - there is no reason to keep session
        //  - errors are irrelevant for the users and mostly just warnings.
        let response_session = auth_session.cleared();

        if let Err(err) = self.session_service.remove_all(user_id).await {
            tracing::warn!("Failed to clear all sessions for user {user_id}: {err:?}");
        }

        Ok(self.page_renderer.redirect(response_session, redirect_url))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn purge_guests(&self, cutoff: DateTime<Utc>, limit: usize) -> Result<PurgeGuestsResult, IdentityError> {
        let deleted_ids = self.user_service.delete_guests(cutoff, limit).await?;
        let deleted = deleted_ids.len();
        tracing::info!("Purged {deleted} guest users older than {cutoff}");

        for user_id in &deleted_ids {
            if let Err(err) = self.session_service.remove_all(*user_id).await {
                tracing::warn!("Failed to clear sessions for purged guest {user_id}: {err:?}");
            }
        }

        Ok(PurgeGuestsResult {
            deleted,
            has_more: deleted == limit,
        })
    }
}

impl AppState {
    pub fn delete_user_handler(&self) -> DeleteUserHandler<'_, PgIdentityDb, RedisSessionDb> {
        DeleteUserHandler::new(self.auth_page_renderer(), self.user_service(), self.session_service())
    }
}
