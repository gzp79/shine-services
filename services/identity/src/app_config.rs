use crate::repositories::DBConfig;
use regex::bytes::Regex;
use serde::{Deserialize, Serialize};
use shine_core::validation::{duration_range, non_zero_duration};
use shine_infra::{serde::duration, web::FeatureConfig};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use url::Url;
use validator::Validate;

#[derive(Clone, Debug, Serialize, Deserialize, Validate)]
#[serde(rename_all = "camelCase")]
pub struct AuthSessionConfig {
    pub external_login_cookie_secret: String,
    pub token_cookie_secret: String,
    /// Secret salt of the CSRF token key, derived together with the session secret. It is not set in the
    /// config files of the deployed stages, it comes from the secrets.
    #[validate(length(min = 16))]
    pub csrf_salt: String,
    /// The time to live of a CSRF token in seconds. A form has to be posted within this time of getting its token.
    #[serde(default = "duration::seconds::<1800>", with = "duration::seconds")]
    #[validate(custom(function = "non_zero_duration"))]
    pub ttl_csrf_token: Duration,

    /// The maximum time to live for an access (remember me) token in seconds
    #[serde(with = "duration::seconds")]
    #[validate(custom(function = "duration_range::<10, 2_592_000>"))]
    pub ttl_access_token: Duration,
    /// The maximum time to live for a single access (one-time-use) token in seconds
    #[serde(with = "duration::seconds")]
    #[validate(custom(function = "duration_range::<10, 2_592_000>"))]
    pub ttl_single_access: Duration,
    /// The maximum time to live for an api-key in seconds
    #[serde(with = "duration::seconds")]
    #[validate(custom(function = "duration_range::<10, 315_360_000>"))]
    pub ttl_api_key: Duration,
    /// The maximum time to live for an email login in seconds
    #[serde(with = "duration::seconds")]
    #[validate(custom(function = "duration_range::<10, 2_592_000>"))]
    pub ttl_email_token: Duration,
    /// The maximum age of a session in seconds since its creation, however often it is refreshed
    #[serde(default = "duration::seconds::<604800>", with = "duration::seconds")]
    pub ttl_session_max: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalUserInfoExtensions {
    GithubEmail,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuth2Config {
    pub authorization_url: String,
    pub token_url: String,
    pub user_info_url: String,
    pub user_info_mapping: HashMap<String, String>,
    pub extensions: HashSet<ExternalUserInfoExtensions>,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: Vec<String>,
    pub ignore_certificates: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OIDCConfig {
    pub discovery_url: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub scopes: Vec<String>,
    pub ignore_certificates: Option<bool>,
    /// Maximum time to store the discovered OIDC client information, like JWKS.
    pub ttl_client: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Validate)]
#[serde(rename_all = "camelCase")]
#[validate(schema(function = "AuthConfig::validate_auth_config"))]
pub struct AuthConfig {
    /// The name of the application
    pub app_name: String,
    /// The URL of the website
    pub home_url: Url,
    /// The URL to handle permanent links and similar redirect URLs
    pub link_url: Url,
    /// The default redirection URL for users in case of an error during the authentication process.
    pub error_url: Url,
    /// The URL base for authentication services. This serves as:
    /// - The source for certain cookie protection parameters, including domain and path.
    /// - The base URL for managing the redirection of external login authentication flows.
    pub auth_base_url: Url,

    /// A list of regex patterns for allowed redirect URLs.
    #[serde(with = "shine_infra::serde::anchored")]
    pub allowed_redirect_urls: Vec<Regex>,

    /// Hex encoded SHA-256 hash of the master key to manage user roles. In production once a user is created it's
    /// highly recommended to disable this feature.
    pub super_user_api_key_hash: Option<String>,

    /// Authentication related cookie configuration.
    #[serde(flatten)]
    #[validate(nested)]
    pub auth_session: AuthSessionConfig,

    /// The time interval before redirecting the user from embedded pages. If not provided, no redirection occurs,
    /// and a value of 0 signifies an immediate redirect.
    pub page_redirect_time: Option<u32>,

    /// Initiates OIDC discovery at startup to identify and rectify any potential misconfigurations.
    pub openid_startup_discovery: bool,
    /// A list of external providers utilizing the (interactive) OpenID Connect login flow.
    pub openid: HashMap<String, OIDCConfig>,
    /// List of external providers utilizing the (interactive) OAuth2 login flow
    pub oauth2: HashMap<String, OAuth2Config>,
}

impl AuthConfig {
    fn validate_auth_config(config: &AuthConfig) -> Result<(), validator::ValidationError> {
        if config.allowed_redirect_urls.is_empty() {
            return Err(validator::ValidationError::new("allowedRedirectUrls")
                .with_message("allowedRedirectUrls must not be empty".into()));
        }
        Ok(())
    }

    pub fn collect_providers(&self) -> Vec<String> {
        let mut providers = Vec::new();
        providers.extend(self.openid.keys().cloned());
        providers.extend(self.oauth2.keys().cloned());
        providers
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(tag = "idEncoder")]
pub enum IdEncoderConfig {
    #[serde(rename_all = "camelCase")]
    Optimus { prime: u64, random: u64 },

    #[serde(rename_all = "camelCase")]
    Harsh { salt: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoNameConfig {
    pub base_name: String,
    #[serde(flatten)]
    pub id_encoder: IdEncoderConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(tag = "type")]
pub enum MailerConfig {
    #[serde(rename_all = "camelCase")]
    Smtp {
        email_domain: String,
        smtp_url: String,
        use_tls: Option<bool>,
        smtp_username: String,
        smtp_password: String,
    },
}

/// The application configuration
#[derive(Debug, Serialize, Deserialize, Validate)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub db: DBConfig,
    pub name: AutoNameConfig,
    #[validate(nested)]
    pub auth: AuthConfig,
    pub mailer: MailerConfig,
}

impl FeatureConfig for AppConfig {
    const NAME: &'static str = "identity";

    fn validate(&self) -> Result<(), anyhow::Error> {
        Validate::validate(self).map_err(anyhow::Error::from)
    }
}

#[cfg(test)]
mod test {
    use axum_extra::extract::cookie;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
    use shine_test::test;

    #[test(skip = "This is not a test but a helper to generate cookie secret")]
    fn generate_cookie_secret() {
        let key = cookie::Key::generate();
        println!("{}", B64.encode(key.master()));
    }
}
