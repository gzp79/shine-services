use crate::{
    app_config::AuthConfig,
    app_state::AppState,
    handlers::AuthMailHandler,
    integration::mailer::EmailSender,
    models::{CreateUserError, EmailAuthError, EmailSenderError, Identity, IdentityError, TokenKind},
    repositories::identity::IdentityDb,
    services::{TokenService, UserService},
};
use shine_infra::{email::Email, language::Language, web::extracts::SiteInfo};
use url::Url;
use uuid::Uuid;

pub struct EmailAuthHandler<'a, IDB, EMS>
where
    IDB: IdentityDb,
    EMS: EmailSender,
{
    auth_config: &'a AuthConfig,
    user_service: &'a UserService<IDB>,
    token_service: &'a TokenService<IDB>,
    auth_mail_handler: AuthMailHandler<'a, EMS>,
}

impl<'a, IDB, EMS> EmailAuthHandler<'a, IDB, EMS>
where
    IDB: IdentityDb,
    EMS: EmailSender,
{
    pub fn new(
        auth_config: &'a AuthConfig,
        user_service: &'a UserService<IDB>,
        token_service: &'a TokenService<IDB>,
        auth_mail_handler: AuthMailHandler<'a, EMS>,
    ) -> Self {
        Self {
            auth_config,
            user_service,
            token_service,
            auth_mail_handler,
        }
    }

    /// Send login/registration email
    /// Creates user if doesn't exist, then sends email with login token
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn send_login_email(
        &self,
        email: &Email,
        remember_me: Option<bool>,
        redirect_url: Option<&Url>,
        site_info: &SiteInfo,
        lang: Option<Language>,
    ) -> Result<Identity, EmailAuthError> {
        let (is_registration, identity) = {
            match self.user_service.create_with_retry(None, Some(email)).await {
                Ok(identity) => {
                    tracing::info!("User {} registered via email", identity.id);
                    (true, identity)
                }
                Err(CreateUserError::IdentityError(IdentityError::EmailConflict)) => {
                    match self.user_service.find_by_email(email).await? {
                        Some(identity) => {
                            tracing::debug!("User found by email: {}", identity.id);
                            (false, identity)
                        }
                        None => return Err(EmailAuthError::IdentityError(IdentityError::UserDeleted)),
                    }
                }
                Err(err) => return Err(err.into()),
            }
        };

        let time_to_live = if is_registration {
            // New user - allow longer time to register
            self.auth_config.auth_session.ttl_access_token
        } else {
            // Existing user - standard login token TTL
            self.auth_config.auth_session.ttl_email_token
        };

        let (token, _token_info) = self
            .token_service
            .create_with_retry(
                identity.id,
                TokenKind::EmailAccess,
                &time_to_live,
                None,
                Some(email.raw()),
                site_info,
            )
            .await?;

        let mut link_url = self
            .auth_config
            .auth_base_url
            .join("token/login")
            .map_err(|err| EmailSenderError::SendFailed(err.to_string()))?;

        {
            let mut query = link_url.query_pairs_mut();
            query.clear();
            query.append_pair("token", &token);
            query.append_pair("captcha", &email.raw_hash());

            if let Some(remember_me) = remember_me {
                query.append_pair("rememberMe", &remember_me.to_string());
            }
            if let Some(redirect_url) = redirect_url {
                query.append_pair("redirectUrl", redirect_url.as_str());
            }
        }

        if is_registration {
            self.auth_mail_handler
                .send_email_register(email.raw(), link_url, &identity.name, lang)
                .await?;
        } else {
            self.auth_mail_handler
                .send_email_login(email.raw(), link_url, &identity.name, lang)
                .await?;
        }

        Ok(identity)
    }

    /// Send email confirmation link
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn start_email_confirm_flow(
        &self,
        user_id: Uuid,
        site_info: &SiteInfo,
        lang: Option<Language>,
    ) -> Result<(), EmailAuthError> {
        let user = self
            .user_service
            .find_by_id(user_id)
            .await?
            .ok_or(IdentityError::UserDeleted)?;
        let email = user.email.as_ref().ok_or(EmailAuthError::MissingEmail)?;

        let ttl = self.auth_config.auth_session.ttl_email_token;

        // Create token via TokenService - automatically deletes old email tokens (uniqueness rule)
        let (token, _token_info) = self
            .token_service
            .create_with_retry(
                user_id,
                TokenKind::EmailAccess,
                &ttl,
                None,              // No fingerprint binding
                Some(email.raw()), // Bind to email being confirmed
                site_info,
            )
            .await?;

        self.auth_mail_handler
            .send_email_confirmation(email.raw(), &token, &user.name, lang)
            .await?;

        Ok(())
    }

    /// Send email change confirmation link
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn start_email_change_flow(
        &self,
        user_id: Uuid,
        new_email: &Email,
        site_info: &SiteInfo,
        lang: Option<Language>,
    ) -> Result<(), EmailAuthError> {
        let user = self
            .user_service
            .find_by_id(user_id)
            .await?
            .ok_or(IdentityError::UserDeleted)?;

        let ttl = self.auth_config.auth_session.ttl_email_token;

        // Create token via TokenService - automatically deletes old email tokens (uniqueness rule)
        let (token, _token_info) = self
            .token_service
            .create_with_retry(
                user_id,
                TokenKind::EmailAccess,
                &ttl,
                None,                  // No fingerprint binding
                Some(new_email.raw()), // Bind to new email
                site_info,
            )
            .await?;

        self.auth_mail_handler
            .send_email_change(new_email.raw(), &token, lang, &user.name)
            .await?;

        Ok(())
    }

    /// Complete email confirmation or change by validating token
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn complete_email_flow(&self, user_id: Uuid, token: &str) -> Result<(), EmailAuthError> {
        // Take any token type (burns wrong types for defense-in-depth)
        let token_info = self.token_service.take(TokenKind::all(), token).await?;

        let (identity, token_data) = token_info.ok_or(EmailAuthError::TokenExpired)?;

        // Verify correct token kind (wrong kinds already burned by take)
        if token_data.kind != TokenKind::EmailAccess {
            tracing::warn!(
                "Wrong token type used in email flow - token burned: user_id={user_id}, token_kind={:?}",
                token_data.kind
            );
            return Err(EmailAuthError::InvalidToken);
        }

        // Check if token is expired
        if token_data.is_expired {
            return Err(EmailAuthError::TokenExpired);
        }

        // Verify token belongs to this user
        if identity.id != user_id {
            return Err(EmailAuthError::TokenWrongUser);
        }

        // Get target email from token's bound email
        let new_email = token_data.bound_email.as_ref().ok_or(EmailAuthError::MissingEmail)?;

        // Update user's email and mark as confirmed
        match self.user_service.update(user_id, None, Some((new_email, true))).await {
            Ok(_) => (),
            Err(IdentityError::EmailConflict) => return Err(EmailAuthError::EmailConflict),
            Err(err) => return Err(EmailAuthError::IdentityError(err)),
        }
        tracing::info!("Email confirmed for user {user_id}");

        Ok(())
    }
}

impl AppState {
    pub fn email_auth_handler(&self) -> EmailAuthHandler<'_, impl IdentityDb, impl EmailSender> {
        EmailAuthHandler::new(
            self.auth_config(),
            self.user_service(),
            self.token_service(),
            self.auth_mail_handler(),
        )
    }
}
