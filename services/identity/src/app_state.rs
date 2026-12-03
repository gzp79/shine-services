use crate::{
    app_config::{AppConfig, IdEncoderConfig, MailerConfig},
    integration::{mailer::smtp::SmtpEmailSender, CaptchaValidator},
    models::events::identity::IdentityTopic,
    repositories::{identity::pg::PgIdentityDb, session::redis::RedisSessionDb},
    services::{CsrfService, LinkService, PermissionService, RoleService, SessionService, TokenService, UserService},
    settings::{IdentitySettings, TokenSettings},
};
use anyhow::{anyhow, Error as AnyError};
use chrono::Duration;
use ring::rand::SystemRandom;
use shine_infra::{
    crypto::{HarshIdEncoder, IdEncoder, OptimusIdEncoder, PrefixedIdEncoder},
    db::{postgres::PgConnectionPool, redis::RedisConnectionPool},
    sync::TopicBus,
    web::{compile_anchored, responses::ProblemConfig, WebAppConfig},
};
use std::sync::Arc;
use tera::Tera;

struct Inner {
    settings: IdentitySettings,
    problem_config: ProblemConfig,
    random: SystemRandom,
    tera: Tera,
    captcha_validator: CaptchaValidator,
    csrf_service: CsrfService,
    permission_service: PermissionService,
    session_service: SessionService<RedisSessionDb>,
    email_sender: SmtpEmailSender,
    events: Arc<TopicBus<IdentityTopic>>,
    user_service: UserService<PgIdentityDb>,
    token_service: TokenService<PgIdentityDb>,
    role_service: RoleService<PgIdentityDb>,
    link_service: LinkService<PgIdentityDb>,
}

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

impl AppState {
    pub async fn new(
        config: &WebAppConfig<AppConfig>,
        postgres_pool: &PgConnectionPool,
        redis_pool: &RedisConnectionPool,
    ) -> Result<Self, AnyError> {
        let config_auth = &config.feature().auth;
        let config_db = &config.feature().db;
        let config_user_name = &config.feature().name;

        let settings = {
            let allowed_redirect_urls = config_auth
                .allowed_redirect_urls
                .iter()
                .map(|r| compile_anchored(r).map_err(|e| anyhow!("allowed_redirect_urls config error: {e}")))
                .collect::<Result<Vec<_>, _>>()?;
            if allowed_redirect_urls.is_empty() {
                return Err(anyhow!("allowed_redirect_urls is empty"));
            }

            IdentitySettings {
                app_name: config_auth.app_name.clone(),
                home_url: config_auth.home_url.clone(),
                auth_base_url: config_auth.auth_base_url.clone(),
                link_url: config_auth.link_url.clone(),
                error_url: config_auth.error_url.clone(),
                token: TokenSettings {
                    ttl_access_token: Duration::seconds(i64::try_from(config_auth.auth_session.ttl_access_token)?),
                    ttl_single_access: Duration::seconds(i64::try_from(config_auth.auth_session.ttl_single_access)?),
                    ttl_api_key: Duration::seconds(i64::try_from(config_auth.auth_session.ttl_api_key)?),
                    ttl_email_login_token: Duration::seconds(i64::try_from(config_auth.auth_session.ttl_email_token)?),
                },
                allowed_redirect_urls,
                allowed_origins: config.service().allowed_origins.clone(),
                external_providers: config_auth.collect_providers(),
                page_redirect_time: config_auth.page_redirect_time,
                super_user_api_key_hash: config_auth.super_user_api_key_hash.clone(),
            }
        };

        let problem_config = ProblemConfig::new(config.service().full_problem_response);

        let tera = {
            let mut tera = Tera::new();
            tera.load_from_glob("tera_templates/**/*").map_err(|e| anyhow!(e))?;
            tera.autoescape_on(vec![".html"]);
            tera
        };

        let captcha_validator = CaptchaValidator::new(&config.service().captcha_secret);

        let csrf_service = CsrfService::new(
            &config.service().session_secret,
            &config_auth.auth_session.csrf_salt,
            config_auth.auth_session.ttl_csrf_token,
        )?;

        let session_service = {
            let ttl_session = std::time::Duration::from_secs(config.service().session_ttl);
            let max_age_session = config_auth.auth_session.ttl_session_max;
            let session_db = RedisSessionDb::new(redis_pool, "".to_string(), ttl_session, max_age_session).await?;
            SessionService::new(session_db)
        };

        let email_sender = {
            match &config.feature().mailer {
                MailerConfig::Smtp {
                    email_domain,
                    smtp_url,
                    use_tls,
                    smtp_username,
                    smtp_password,
                } => SmtpEmailSender::new(
                    email_domain,
                    smtp_url,
                    use_tls.unwrap_or(true),
                    smtp_username,
                    smtp_password,
                )
                .map_err(|e| anyhow!(e))?,
            }
        };

        let events = Arc::new(TopicBus::<IdentityTopic>::new());
        let identity_db = PgIdentityDb::new(postgres_pool, &config_db.email_protection).await?;

        let user_service = {
            let user_name_generator: Box<dyn IdEncoder> = match &config_user_name.id_encoder {
                IdEncoderConfig::Optimus { prime, random } => Box::new(PrefixedIdEncoder::new(
                    &config_user_name.base_name,
                    OptimusIdEncoder::new(*prime, *random),
                )),
                IdEncoderConfig::Harsh { salt } => Box::new(PrefixedIdEncoder::new(
                    &config_user_name.base_name,
                    HarshIdEncoder::new(salt)?,
                )),
            };
            UserService::new(identity_db.clone(), user_name_generator, Arc::clone(&events))
        };

        let token_service = TokenService::new(identity_db.clone());

        let role_service = RoleService::new(identity_db.clone(), Arc::clone(&events));

        let link_service = LinkService::new(identity_db, Arc::clone(&events));

        Ok(Self(Arc::new(Inner {
            settings,
            problem_config,
            random: SystemRandom::new(),
            tera,
            captcha_validator,
            csrf_service,
            permission_service: PermissionService::new(),
            session_service,
            email_sender,
            events,
            user_service,
            token_service,
            role_service,
            link_service,
        })))
    }

    pub fn settings(&self) -> &IdentitySettings {
        &self.0.settings
    }

    pub fn problem_config(&self) -> &ProblemConfig {
        &self.0.problem_config
    }

    pub fn tera(&self) -> &Tera {
        &self.0.tera
    }

    pub fn captcha_validator(&self) -> &CaptchaValidator {
        &self.0.captcha_validator
    }

    pub fn csrf_service(&self) -> &CsrfService {
        &self.0.csrf_service
    }

    pub fn permission_service(&self) -> &PermissionService {
        &self.0.permission_service
    }

    pub fn session_service(&self) -> &SessionService<RedisSessionDb> {
        &self.0.session_service
    }

    pub fn email_sender(&self) -> &SmtpEmailSender {
        &self.0.email_sender
    }

    pub fn random(&self) -> &SystemRandom {
        &self.0.random
    }

    pub fn events(&self) -> &Arc<TopicBus<IdentityTopic>> {
        &self.0.events
    }

    pub fn user_service(&self) -> &UserService<PgIdentityDb> {
        &self.0.user_service
    }

    pub fn token_service(&self) -> &TokenService<PgIdentityDb> {
        &self.0.token_service
    }

    pub fn role_service(&self) -> &RoleService<PgIdentityDb> {
        &self.0.role_service
    }

    pub fn link_service(&self) -> &LinkService<PgIdentityDb> {
        &self.0.link_service
    }
}
