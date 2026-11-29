use crate::{
    app_state::AppState,
    models::{Identity, Session},
    repositories::{
        identity::{pg::PgIdentityDb, IdentityDb},
        session::{redis::RedisSessionDb, SessionDb},
    },
    services::{LinkService, RoleService, SessionService, UserService},
};
use shine_infra::{
    session::{CurrentUser, SessionKey},
    web::{
        extracts::{ClientFingerprint, SiteInfo},
        responses::Problem,
    },
};
use uuid::Uuid;

pub struct UserInfo {
    pub identity: Identity,
    pub roles: Vec<String>,
    pub is_linked: bool,
}

fn current_user(session: Session, key: SessionKey) -> CurrentUser {
    CurrentUser {
        user_id: session.info.user_id,
        key,
        session_start: session.info.created_at,
        session_end: session.expire_at,
        name: session.user.name,
        roles: session.user.roles,
        is_email_confirmed: session.user.is_email_confirmed,
        is_linked: session.user.is_linked,
        fingerprint: session.info.fingerprint,
    }
}

pub struct UserSessionHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    user_service: &'a UserService<IDB>,
    link_service: &'a LinkService<IDB>,
    role_service: &'a RoleService<IDB>,
    session_service: &'a SessionService<SDB>,
}

impl<'a, IDB, SDB> UserSessionHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    pub fn new(
        user_service: &'a UserService<IDB>,
        link_service: &'a LinkService<IDB>,
        role_service: &'a RoleService<IDB>,
        session_service: &'a SessionService<SDB>,
    ) -> Self {
        Self {
            user_service,
            link_service,
            role_service,
            session_service,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_user_info(&self, user_id: Uuid) -> Result<Option<UserInfo>, Problem> {
        // get the version first as newer role is fine, but a deprecated role set is not ok
        // this order ensures the role and other data are at least as fresh as the version

        let identity = match self.user_service.find_by_id(user_id).await? {
            Some(identity) => identity,
            None => return Ok(None),
        };

        let is_linked = self.link_service.is_linked(user_id).await?;

        let roles = match self.role_service.get_roles(user_id).await? {
            Some(roles) => roles,
            None => return Ok(None),
        };

        Ok(Some(UserInfo { identity, roles, is_linked }))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn create_user_session(
        &self,
        identity: &Identity,
        fingerprint: &ClientFingerprint,
        site_info: &SiteInfo,
    ) -> Result<Option<CurrentUser>, Problem> {
        let is_linked = self.link_service.is_linked(identity.id).await?;
        let roles = match self.role_service.get_roles(identity.id).await? {
            Some(roles) => roles,
            None => return Ok(None),
        };

        // Create session
        tracing::debug!("Creating session for identity: {}", identity.id);
        let (user_session, user_session_key) = self
            .session_service
            .create(identity, roles, is_linked, fingerprint, site_info)
            .await?;

        Ok(Some(current_user(user_session, user_session_key)))
    }

    /// Keep an open session alive: bring its user data in line with Postgres and start its lifetime again.
    /// Returns `None` when there is nothing to keep alive: the session is gone, or the identity was deleted, in
    /// which case all the sessions of the user are removed.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn refresh_session(
        &self,
        user_id: Uuid,
        session_key: &SessionKey,
    ) -> Result<Option<CurrentUser>, Problem> {
        let Some(user_info) = self.get_user_info(user_id).await? else {
            tracing::info!("User ({user_id}) not found, removing all the sessions");
            self.session_service.remove_all(user_id).await?;
            return Ok(None);
        };

        let session = self
            .session_service
            .refresh(session_key, &user_info.identity, &user_info.roles, user_info.is_linked)
            .await?;
        Ok(session.map(|session| current_user(session, *session_key)))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn refresh_user_session(&self, user_id: Uuid) -> Result<(), Problem> {
        match self.get_user_info(user_id).await {
            Ok(Some(user_info)) => {
                // at this point the identity DB has been updated, thus any new session will contain the information
                // not older than the user info just request, thus it should be not an issue if a user signs in
                // during this update process. If there is a frequent update the version should trigger an
                // refresh on the session anyway.
                self.session_service
                    .update_all(&user_info.identity, &user_info.roles, user_info.is_linked)
                    .await?;
                Ok(())
            }
            Ok(None) => {
                tracing::info!("User ({user_id}) not found, removing all the sessions");
                self.session_service.remove_all(user_id).await?;
                Ok(())
            }
            Err(err) => {
                //self.session_service.remove_all(user_id).await?; - keep sessions, it could be a temporary issue
                Err(err)
            }
        }
    }
}

impl AppState {
    pub fn user_session_handler(&self) -> UserSessionHandler<'_, PgIdentityDb, RedisSessionDb> {
        UserSessionHandler::new(
            self.user_service(),
            self.link_service(),
            self.role_service(),
            self.session_service(),
        )
    }
}
