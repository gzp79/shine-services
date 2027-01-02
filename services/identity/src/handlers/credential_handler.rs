use crate::{
    app_config::AuthConfig,
    app_state::AppState,
    handlers::UserSessionHandler,
    models::{AuthError, AuthSession, AuthenticationFailure, Identity, IdentityError, TokenCookie, TokenKind},
    repositories::{
        identity::{pg::PgIdentityDb, IdentityDb},
        session::{redis::RedisSessionDb, SessionDb},
    },
    services::{SessionService, TokenService},
};
use shine_infra::web::extracts::{ClientFingerprint, SiteInfo};

/// Describes how to issue the access token when completing a login.
pub enum TokenIssuance {
    /// Do not create an access token.
    Skip,
    /// Create a fresh access token.
    Create,
    /// Create a fresh access token and retire the previous one (cookie rotation).
    Rotate(String),
}

/// Handler for the credentials of a client: issuing them after a successful authentication and revoking them.
///
/// The credentials are the access token (remember me) and the user session. The handler works on the `AuthSession`
/// of a flow and produces no page: the caller turns the result or the failure into one.
pub struct CredentialHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    user_session_handler: UserSessionHandler<'a, IDB, SDB>,
    auth_config: &'a AuthConfig,
    token_service: &'a TokenService<IDB>,
    session_service: &'a SessionService<SDB>,
}

impl<'a, IDB, SDB> CredentialHandler<'a, IDB, SDB>
where
    IDB: IdentityDb,
    SDB: SessionDb,
{
    pub fn new(
        user_session_handler: UserSessionHandler<'a, IDB, SDB>,
        auth_config: &'a AuthConfig,
        token_service: &'a TokenService<IDB>,
        session_service: &'a SessionService<SDB>,
    ) -> Self {
        Self {
            user_session_handler,
            auth_config,
            token_service,
            session_service,
        }
    }

    /// Issue the credentials of the identity: an access token (by `issuance`) and a user session.
    ///
    /// The session has to be cleared of its credentials and external login by the caller. On failure the error comes
    /// with the session as it is at that point, which is what the client has to be answered with.
    #[tracing::instrument(level = "debug", skip_all)]
    #[allow(clippy::result_large_err, reason = "Credential failures carry the response session.")]
    pub async fn issue(
        &self,
        identity: Identity,
        issuance: TokenIssuance,
        auth_session: AuthSession,
        fingerprint: &ClientFingerprint,
        site_info: &SiteInfo,
    ) -> Result<AuthSession, AuthenticationFailure> {
        assert!(auth_session.user_session().is_none(), "Session shall have been cleared");
        assert!(
            auth_session.external_login().is_none(),
            "External login cookie shall have been cleared"
        );

        let auth_session = match issuance {
            TokenIssuance::Skip => auth_session.with_access(None).with_session(None),
            TokenIssuance::Create | TokenIssuance::Rotate(_) => {
                let rotated_token = if let TokenIssuance::Rotate(t) = issuance {
                    Some(t)
                } else {
                    None
                };
                tracing::debug!("Creating access token for identity: {}", identity.id);
                let (token, token_info) = self
                    .token_service
                    .create_with_retry(
                        identity.id,
                        TokenKind::Access,
                        &self.auth_config.auth_session.ttl_access_token,
                        Some(fingerprint),
                        None,
                        site_info,
                    )
                    .await
                    .map_err(|err| failure(&auth_session, err))?;
                auth_session
                    .with_access(Some(TokenCookie {
                        user_id: identity.id,
                        key: token,
                        expire_at: token_info.expire_at,
                        revoked_token: rotated_token,
                    }))
                    .with_session(None)
            }
        };

        let Some(user_session) = self
            .user_session_handler
            .create_user_session(&identity, fingerprint, site_info)
            .await
            .map_err(|err| failure(&auth_session, err))?
        else {
            tracing::warn!("User {} has been deleted during login", identity.id);
            return Err(AuthenticationFailure {
                error: IdentityError::UserDeleted.into(),
                auth_session: auth_session.with_access(None),
            });
        };

        tracing::info!("Credentials established for: {}", identity.id);
        Ok(auth_session.with_session(Some(user_session)))
    }

    /// Clear the access token and revoke it (and the token it rotates out) from the token store.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn revoke_access(&self, mut auth_session: AuthSession) -> AuthSession {
        if let Some(token_cookie) = auth_session.take_access() {
            if let Some(revoked_token) = &token_cookie.revoked_token {
                if let Err(err) = self.token_service.delete(TokenKind::Access, revoked_token).await {
                    tracing::error!("Failed to revoke access token: {err}");
                }
            }
            if let Err(err) = self.token_service.delete(TokenKind::Access, &token_cookie.key).await {
                tracing::error!("Failed to revoke access token: {err}");
            }
        }
        auth_session
    }

    /// Clear the user session and revoke it from the session store.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn revoke_session(&self, mut auth_session: AuthSession) -> AuthSession {
        if let Some(session) = auth_session.take_session() {
            if let Err(err) = self.session_service.remove(session.user_id, &session.key).await {
                tracing::error!("Failed to revoke session for user {}: {err}", session.user_id);
            }
        }
        auth_session
    }

    /// Revoke both the access token and the user session. A failing store is only logged, the client is not able to
    /// do anything about it and the credentials expire anyway.
    pub async fn revoke_all(&self, auth_session: AuthSession) -> AuthSession {
        let auth_session = self.revoke_access(auth_session).await;
        self.revoke_session(auth_session).await
    }
}

/// A failure with a copy of the session as it is now.
fn failure<E: Into<AuthError>>(auth_session: &AuthSession, error: E) -> AuthenticationFailure {
    AuthenticationFailure {
        error: error.into(),
        auth_session: auth_session.clone(),
    }
}

impl AppState {
    pub fn credential_handler(&self) -> CredentialHandler<'_, PgIdentityDb, RedisSessionDb> {
        CredentialHandler::new(
            self.user_session_handler(),
            self.auth_config(),
            self.token_service(),
            self.session_service(),
        )
    }
}
