use crate::{
    app_config::AppConfig,
    models::{AuthSessionMeta, CookieScope},
};
use axum_extra::extract::cookie::Key;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use shine_infra::web::WebAppConfig;
use thiserror::Error as ThisError;

#[derive(Debug, ThisError)]
pub enum AuthSessionConfigError {
    #[error("Missing or invalid domain for application home")]
    MissingHomeDomain,
    #[error("Invalid session secret: {0}")]
    InvalidSecret(String),
    #[error("Missing domain for auth scope")]
    MissingDomain,
    #[error("Auth and web should have the same domain (without subdomains)")]
    InvalidApiDomain,
}

impl AuthSessionMeta {
    /// Create the settings of the auth cookies from the configuration.
    pub fn from_config(config: &WebAppConfig<AppConfig>) -> Result<Self, AuthSessionConfigError> {
        let config_auth = &config.feature().auth;
        let config_auth_session = &config_auth.auth_session;

        let home_url = &config_auth.home_url;
        let home_domain = home_url.domain().ok_or(AuthSessionConfigError::MissingHomeDomain)?;
        let domain = cookie_domain(home_domain)?;

        let auth_base = &config_auth.auth_base_url;
        let auth_domain = auth_base
            .domain()
            .ok_or(AuthSessionConfigError::MissingDomain)?
            .to_string();
        let auth_path = auth_base.path().to_string();
        if !is_in_domain(&auth_domain, &domain) {
            tracing::error!("Non-matching domains, home:{home_domain}, auth: {auth_domain}, common:{domain}");
            return Err(AuthSessionConfigError::InvalidApiDomain);
        }

        Ok(AuthSessionMeta::new(
            cookie_scope(&config.service().session_secret, domain, "/".into())?,
            cookie_scope(
                &config_auth_session.external_login_cookie_secret,
                auth_domain.clone(),
                auth_path.clone(),
            )?,
            cookie_scope(&config_auth_session.token_cookie_secret, auth_domain, auth_path)?,
        ))
    }
}

/// The domain the session cookie is set for aware of the public suffix list
/// (`example.co.uk` for `www.example.co.uk`, not `co.uk`).
fn cookie_domain(host: &str) -> Result<String, AuthSessionConfigError> {
    psl::domain_str(host)
        .map(str::to_string)
        .ok_or(AuthSessionConfigError::MissingHomeDomain)
}

/// Whether `host` is `domain` itself or one of its subdomains, compared on a label boundary and case-insensitively.
fn is_in_domain(host: &str, domain: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let domain = domain.to_ascii_lowercase();
    host == domain || host.strip_suffix(&domain).is_some_and(|prefix| prefix.ends_with('.'))
}

fn cookie_scope(secret: &str, domain: String, path: String) -> Result<CookieScope, AuthSessionConfigError> {
    let key = B64
        .decode(secret)
        .map_err(|err| AuthSessionConfigError::InvalidSecret(format!("{err}")))?;
    let secret = Key::try_from(&key[..]).map_err(|err| AuthSessionConfigError::InvalidSecret(format!("{err}")))?;
    Ok(CookieScope { secret, domain, path })
}

#[cfg(test)]
#[path = "auth_session_meta_test.rs"]
mod auth_session_meta_test;
