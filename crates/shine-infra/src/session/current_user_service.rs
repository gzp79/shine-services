use crate::{
    db::redis::RedisConnectionPool,
    session::{CurrentUser, SessionKey, UserSessionError},
    web::ServiceConfig,
};
use axum::Extension;
use axum_extra::extract::cookie::Key;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use chrono::{DateTime, TimeZone, Utc};
use redis::Script;
use serde::Deserialize;
use std::sync::Arc;
use tracing::instrument;
use uuid::Uuid;

static READ_SESSION_SCRIPT: std::sync::LazyLock<Script> = std::sync::LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local hash = KEYS[1]
local field = ARGV[1]
local info = redis.call('HGET', hash, field .. ':info')
local user = redis.call('HGET', hash, field .. ':user')
local expiry = tonumber(redis.call('HGET', hash, field .. ':expires_at'))
if not info or not user or not expiry or expiry <= now_ms then return nil end
return {info, user, expiry}
"#,
    )
});

/// Read-only access to the authoritative session snapshot in Redis.
pub struct SessionStore {
    cookie_name: String,
    cookie_secret: Key,
    key_prefix: String,
    redis: RedisConnectionPool,
}

impl SessionStore {
    pub fn new(
        name_suffix: Option<&str>,
        cookie_secret: &str,
        key_prefix: &str,
        redis: RedisConnectionPool,
    ) -> Result<Self, UserSessionError> {
        let name_suffix = name_suffix.unwrap_or_default();
        let cookie_secret = {
            let key = B64
                .decode(cookie_secret)
                .map_err(|err| UserSessionError::InvalidSecret(format!("{err}")))?;
            Key::try_from(&key[..]).map_err(|err| UserSessionError::InvalidSecret(format!("{err}")))?
        };
        Ok(Self {
            cookie_name: format!("sid{name_suffix}"),
            cookie_secret,
            key_prefix: key_prefix.to_string(),
            redis,
        })
    }

    pub fn cookie_name(&self) -> &str {
        &self.cookie_name
    }

    pub fn cookie_secret(&self) -> &Key {
        &self.cookie_secret
    }

    pub fn redis_pool(&self) -> &RedisConnectionPool {
        &self.redis
    }

    pub async fn from_config(stage: &str, config: &ServiceConfig) -> Result<Self, UserSessionError> {
        let redis = crate::db::redis::create_redis_pool(stage, config.session_redis_cns.as_str())
            .await
            .map_err(UserSessionError::RedisPoolError)?;
        Self::new(None, &config.session_secret, "", redis)
    }

    pub fn create_layer(self) -> Extension<Arc<Self>> {
        Extension(Arc::new(self))
    }

    #[instrument(
        name = "session_store_lookup",
        level = "debug",
        skip_all,
        fields(user_id = %user_id, session_fp = ?session_key)
    )]
    pub async fn get_current_user(
        &self,
        user_id: Uuid,
        session_key: SessionKey,
    ) -> Result<CurrentUser, UserSessionError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SessionInfo {
            created_at: DateTime<Utc>,
            fingerprint: String,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SessionUser {
            name: String,
            is_email_confirmed: bool,
            is_linked: bool,
            roles: Vec<String>,
        }

        let key_hash = session_key.key_hash();
        let shard = user_id.as_bytes()[0] % 64;
        let user_key = format!("{}session:{{{shard:02x}}}:{}", self.key_prefix, user_id.as_simple());
        let mut client = self.redis.get().await.map_err(UserSessionError::RedisPoolError)?;
        let raw: Option<(String, String, i64)> = READ_SESSION_SCRIPT
            .key(user_key)
            .arg(key_hash)
            .invoke_async(&mut *client)
            .await
            .map_err(UserSessionError::RedisError)?;
        let Some((info, user, expires_at_ms)) = raw else {
            return Err(UserSessionError::SessionExpired);
        };
        let info: SessionInfo = serde_json::from_str(&info).map_err(|err| {
            UserSessionError::RedisError(redis::RedisError::from((
                redis::ErrorKind::UnexpectedReturnType,
                "invalid stored session metadata",
                err.to_string(),
            )))
        })?;
        let user: SessionUser = serde_json::from_str(&user).map_err(|err| {
            UserSessionError::RedisError(redis::RedisError::from((
                redis::ErrorKind::UnexpectedReturnType,
                "invalid stored session user data",
                err.to_string(),
            )))
        })?;
        let session_end = Utc
            .timestamp_millis_opt(expires_at_ms)
            .single()
            .ok_or(UserSessionError::SessionExpired)?;

        Ok(CurrentUser {
            user_id,
            key: session_key,
            session_start: info.created_at,
            session_end,
            name: user.name,
            is_email_confirmed: user.is_email_confirmed,
            is_linked: user.is_linked,
            roles: user.roles,
            fingerprint: info.fingerprint,
        })
    }
}
