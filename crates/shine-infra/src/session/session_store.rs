use crate::{
    db::redis::RedisConnectionPool,
    session::{CurrentUser, SessionKey, UserSessionError},
    web::ServiceConfig,
};
use axum::Extension;
use axum_extra::extract::cookie::Key;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use chrono::{TimeZone, Utc};
use redis::{FromRedisValue, Script};
use serde::Deserialize;
use std::sync::Arc;
use tracing::instrument;
use uuid::Uuid;

/// Number of shards (cluster hash tags) the session hashes are spread over.
const SHARD_COUNT: u8 = 64;

/// Reads sessions of one shard. `KEYS[i]` is the user hash and `ARGV[i]` the session field prefix of the
/// i-th session; the reply has one entry per session, `false` (nil) for a missing or expired one. All keys must be
/// in the same hash slot (cluster), see `SessionStore::batches`.
static READ_SESSIONS_SCRIPT: std::sync::LazyLock<Script> = std::sync::LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local result = {}
for i, hash in ipairs(KEYS) do
    local field = ARGV[i]
    local info = redis.call('HGET', hash, field .. ':info')
    local user = redis.call('HGET', hash, field .. ':user')
    local expiry = tonumber(redis.call('HGET', hash, field .. ':expires_at'))
    local created = tonumber(redis.call('HGET', hash, field .. ':created_at'))
    if not info or not user or not expiry or not created or expiry <= now_ms then
        result[i] = false
    else
        result[i] = {info, user, expiry, created}
    end
end
return result
"#,
    )
});

/// Same lookup as [`READ_SESSIONS_SCRIPT`] but only tells if the session is alive: the reply has one `1` or `0`
/// per session and no session data, so it is cheap enough to run for every connection on a short interval.
static CHECK_SESSIONS_SCRIPT: std::sync::LazyLock<Script> = std::sync::LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local result = {}
for i, hash in ipairs(KEYS) do
    local field = ARGV[i]
    local expiry = tonumber(redis.call('HGET', hash, field .. ':expires_at'))
    if expiry and expiry > now_ms
        and redis.call('HEXISTS', hash, field .. ':created_at') == 1
        and redis.call('HEXISTS', hash, field .. ':info') == 1
        and redis.call('HEXISTS', hash, field .. ':user') == 1 then
        result[i] = 1
    else
        result[i] = 0
    end
end
return result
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
        self.get_current_users(&[(user_id, session_key)])
            .await?
            .pop()
            .unwrap_or(Err(UserSessionError::SessionExpired))
    }

    /// Looks up many sessions with a single Redis round trip.
    ///
    /// The outer error means the lookup itself failed (Redis unavailable); the inner results are in the order
    /// of `sessions`, and an unknown or expired session is `SessionExpired`. Keep the batches bounded (hundreds,
    /// not millions), a script reads its whole group without interruption.
    #[instrument(name = "session_store_batch_lookup", level = "debug", skip_all, fields(count = sessions.len()))]
    pub async fn get_current_users(
        &self,
        sessions: &[(Uuid, SessionKey)],
    ) -> Result<Vec<Result<CurrentUser, UserSessionError>>, UserSessionError> {
        let raw: Vec<Option<(String, String, i64, i64)>> = self.run_grouped(&READ_SESSIONS_SCRIPT, sessions).await?;
        Ok(sessions
            .iter()
            .zip(raw)
            .map(|(&(user_id, session_key), raw)| match raw {
                Some((info, user, expires_at_ms, created_at_ms)) => {
                    parse_session(user_id, session_key, &info, &user, created_at_ms, expires_at_ms)
                }
                None => Err(UserSessionError::SessionExpired),
            })
            .collect())
    }

    /// Tells for many sessions at once if they are still alive, with a single Redis round trip and without
    /// transferring any session data. Use [`Self::get_current_users`] if the user data is needed.
    ///
    /// The outer error means the check itself failed (Redis unavailable); the result has one entry per session in
    /// the order of `sessions`, `false` for an unknown or expired one.
    #[instrument(name = "session_store_batch_check", level = "debug", skip_all, fields(count = sessions.len()))]
    pub async fn are_sessions_valid(&self, sessions: &[(Uuid, SessionKey)]) -> Result<Vec<bool>, UserSessionError> {
        self.run_grouped(&CHECK_SESSIONS_SCRIPT, sessions).await
    }

    /// Runs `script` for every session and returns the replies in the order of `sessions`.
    ///
    /// Runs `script` for every session, one script call per batch, and returns the replies in the order of
    /// `sessions`.
    async fn run_grouped<T: FromRedisValue>(
        &self,
        script: &Script,
        sessions: &[(Uuid, SessionKey)],
    ) -> Result<Vec<T>, UserSessionError> {
        if sessions.is_empty() {
            return Ok(Vec::new());
        }

        let mut client = self.redis.get().await.map_err(UserSessionError::RedisPoolError)?;
        let mut results: Vec<Option<T>> = sessions.iter().map(|_| None).collect();
        for indices in Self::batches(sessions) {
            let mut invocation = script.prepare_invoke();
            for &index in &indices {
                let (user_id, session_key) = &sessions[index];
                invocation.key(self.hash_key(*user_id)).arg(session_key.key_hash());
            }
            let replies: Vec<T> = invocation
                .invoke_async(&mut *client)
                .await
                .map_err(UserSessionError::RedisError)?;
            if replies.len() != indices.len() {
                return Err(UserSessionError::RedisError(redis::RedisError::from((
                    redis::ErrorKind::UnexpectedReturnType,
                    "session batch reply length mismatch",
                ))));
            }
            for (&index, value) in indices.iter().zip(replies) {
                results[index] = Some(value);
            }
        }

        Ok(results.into_iter().flatten().collect())
    }

    /// Splits the sessions into batches, one script call each. Returns the indices into `sessions` per batch.
    ///
    /// Redis Cluster allows a script to touch only keys of a single hash slot, and keys share a slot when they
    /// have the same hash tag. The tag of a session key is its `{shard}`, see [`Self::hash_key`]. Single-node Redis
    /// has no such limit, so everything goes into one batch for now.
    /// TODO(cluster): return one batch per shard (`shard_of(user_id)`); nothing else in the lookups depends on it.
    fn batches(sessions: &[(Uuid, SessionKey)]) -> Vec<Vec<usize>> {
        vec![(0..sessions.len()).collect()]
    }

    /// Key of the hash holding all sessions of the user. The `{shard}` part is the cluster hash tag.
    fn hash_key(&self, user_id: Uuid) -> String {
        let shard = user_id.as_bytes()[0] % SHARD_COUNT;
        format!("{}session:{{{shard:02x}}}:{}", self.key_prefix, user_id.as_simple())
    }
}

fn invalid_stored(what: &'static str, err: serde_json::Error) -> UserSessionError {
    UserSessionError::RedisError(redis::RedisError::from((
        redis::ErrorKind::UnexpectedReturnType,
        what,
        err.to_string(),
    )))
}

fn parse_session(
    user_id: Uuid,
    session_key: SessionKey,
    info: &str,
    user: &str,
    created_at_ms: i64,
    expires_at_ms: i64,
) -> Result<CurrentUser, UserSessionError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SessionInfo {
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

    let info: SessionInfo =
        serde_json::from_str(info).map_err(|err| invalid_stored("invalid stored session metadata", err))?;
    let user: SessionUser =
        serde_json::from_str(user).map_err(|err| invalid_stored("invalid stored session user data", err))?;
    let session_start = Utc
        .timestamp_millis_opt(created_at_ms)
        .single()
        .ok_or(UserSessionError::SessionExpired)?;
    let session_end = Utc
        .timestamp_millis_opt(expires_at_ms)
        .single()
        .ok_or(UserSessionError::SessionExpired)?;

    Ok(CurrentUser {
        user_id,
        key: session_key,
        session_start,
        session_end,
        name: user.name,
        is_email_confirmed: user.is_email_confirmed,
        is_linked: user.is_linked,
        roles: user.roles,
        fingerprint: info.fingerprint,
    })
}
