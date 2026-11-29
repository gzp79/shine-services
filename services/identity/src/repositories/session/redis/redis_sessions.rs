use crate::{
    models::{Identity, Session, SessionError, SessionInfo, SessionUser},
    repositories::session::{redis::RedisSessionDbContext, Sessions},
};
use chrono::{DateTime, TimeZone, Utc};
use redis::{AsyncCommands, Script};
use serde::{Deserialize, Serialize};
use shine_infra::{db::redis::RedisError, web::extracts::SiteInfo};
use tracing::instrument;
use uuid::Uuid;

static CREATE_SCRIPT: std::sync::LazyLock<Script> = std::sync::LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local hash = KEYS[1]
local field = ARGV[1]
local expiry_field = field .. ':expires_at'
local expiry = tonumber(redis.call('HGET', hash, expiry_field))
if expiry and expiry > now_ms then return nil end
redis.call('HDEL', hash, field .. ':info', field .. ':user', expiry_field)
local ttl = tonumber(ARGV[4]) * 1000
local new_expiry = now_ms + ttl
redis.call('HSET', hash,
    field .. ':info', ARGV[2],
    field .. ':user', ARGV[3],
    expiry_field, new_expiry)
if redis.call('PTTL', hash) < ttl then redis.call('PEXPIRE', hash, ttl) end
return new_expiry
"#,
    )
});

static UPDATE_USER_SCRIPT: std::sync::LazyLock<Script> = std::sync::LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local hash = KEYS[1]
local field = ARGV[1]
local expiry_field = field .. ':expires_at'
local expiry = tonumber(redis.call('HGET', hash, expiry_field))
if not expiry or expiry <= now_ms or not redis.call('HGET', hash, field .. ':info') then
    redis.call('HDEL', hash, field .. ':info', field .. ':user', expiry_field)
    return nil
end
local ttl = tonumber(ARGV[3]) * 1000
expiry = now_ms + ttl
redis.call('HSET', hash, field .. ':user', ARGV[2], expiry_field, expiry)
if redis.call('PTTL', hash) < ttl then redis.call('PEXPIRE', hash, ttl) end
return expiry
"#,
    )
});

static FIND_SESSION_SCRIPT: std::sync::LazyLock<Script> = std::sync::LazyLock::new(|| {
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

static LIST_SESSIONS_SCRIPT: std::sync::LazyLock<Script> = std::sync::LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local hash = KEYS[1]
local values = redis.call('HGETALL', hash)
local sessions = {}
for i = 1, #values, 2 do
    local expiry_field = values[i]
    if string.sub(expiry_field, -11) == ':expires_at' then
        local expiry = tonumber(values[i + 1])
        local field = string.sub(expiry_field, 1, #expiry_field - 11)
        if expiry <= now_ms then
            redis.call('HDEL', hash, field .. ':info', field .. ':user', expiry_field)
        else
            local info = redis.call('HGET', hash, field .. ':info')
            local user = redis.call('HGET', hash, field .. ':user')
            if info and user then
                table.insert(sessions, {field, info, user, expiry})
            else
                redis.call('HDEL', hash, field .. ':info', field .. ':user', expiry_field)
            end
        end
    end
end
return sessions
"#,
    )
});

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct RedisSessionInfo {
    created_at: DateTime<Utc>,
    fingerprint: String,
    agent: String,
    country: Option<String>,
    region: Option<String>,
    city: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct RedisSessionUser {
    name: String,
    is_email_confirmed: bool,
    is_linked: bool,
    roles: Vec<String>,
}

fn session_hash_key(prefix: &str, user_id: Uuid) -> String {
    let shard = user_id.as_bytes()[0] % 64;
    format!("{prefix}session:{{{shard:02x}}}:{}", user_id.as_simple())
}

fn create_session_info(user_id: Uuid, key_hash: String, info: RedisSessionInfo) -> SessionInfo {
    SessionInfo {
        created_at: info.created_at,
        user_id,
        key_hash,
        fingerprint: info.fingerprint,
        site_info: SiteInfo {
            agent: info.agent,
            country: info.country,
            region: info.region,
            city: info.city,
        },
    }
}

fn create_session(
    user_id: Uuid,
    key_hash: String,
    info: RedisSessionInfo,
    user: RedisSessionUser,
    expires_at_ms: i64,
) -> Result<Session, SessionError> {
    let expires_at = Utc
        .timestamp_millis_opt(expires_at_ms)
        .single()
        .ok_or(SessionError::InvalidKey)?;
    Ok(Session {
        info: create_session_info(user_id, key_hash, info),
        user: SessionUser {
            name: user.name,
            is_email_confirmed: user.is_email_confirmed,
            is_linked: user.is_linked,
            roles: user.roles,
        },
        expire_at: expires_at,
    })
}

impl RedisSessionDbContext<'_> {
    fn key_for_user(&self, user_id: Uuid) -> String {
        session_hash_key(self.key_prefix, user_id)
    }

    async fn list_sessions(&mut self, user_id: Uuid) -> Result<Vec<Session>, SessionError> {
        let raw: Vec<(String, String, String, i64)> = LIST_SESSIONS_SCRIPT
            .key(self.key_for_user(user_id))
            .invoke_async(&mut *self.client)
            .await
            .map_err(RedisError::RawError)?;
        raw.into_iter()
            .map(|(key_hash, info, user, expires_at_ms)| {
                let info =
                    serde_json::from_str(&info).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
                let user =
                    serde_json::from_str(&user).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
                create_session(user_id, key_hash, info, user, expires_at_ms)
            })
            .collect()
    }
}

impl Sessions for RedisSessionDbContext<'_> {
    #[instrument(level = "info", skip_all, fields(user_id = %identity.id))]
    async fn store_session(
        &mut self,
        created_at: DateTime<Utc>,
        session_key_hash: String,
        fingerprint: String,
        site_info: &SiteInfo,
        identity: &Identity,
        roles: Vec<String>,
        is_linked: bool,
    ) -> Result<Session, SessionError> {
        let key = self.key_for_user(identity.id);
        let info = RedisSessionInfo {
            created_at,
            fingerprint,
            agent: site_info.agent.clone(),
            country: site_info.country.clone(),
            region: site_info.region.clone(),
            city: site_info.city.clone(),
        };
        let user = RedisSessionUser {
            name: identity.name.clone(),
            is_email_confirmed: identity.is_email_confirmed,
            is_linked,
            roles,
        };
        let expires_at_ms: Option<i64> = CREATE_SCRIPT
            .key(key)
            .arg(&session_key_hash)
            .arg(serde_json::to_string(&info).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?)
            .arg(serde_json::to_string(&user).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?)
            .arg(self.ttl_session)
            .invoke_async(&mut *self.client)
            .await
            .map_err(RedisError::RawError)?;
        let Some(expires_at_ms) = expires_at_ms else {
            tracing::warn!("Session key conflict, user:[{}]", identity.id);
            return Err(SessionError::KeyConflict);
        };
        create_session(identity.id, session_key_hash, info, user, expires_at_ms)
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn find_all_session_hashes_by_user(&mut self, user_id: Uuid) -> Result<Vec<String>, SessionError> {
        Ok(self
            .list_sessions(user_id)
            .await?
            .into_iter()
            .map(|session| session.info.key_hash)
            .collect())
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn find_all_sessions_by_user(&mut self, user_id: Uuid) -> Result<Vec<Session>, SessionError> {
        self.list_sessions(user_id).await
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn find_session_by_hash(
        &mut self,
        user_id: Uuid,
        session_key_hash: &str,
    ) -> Result<Option<Session>, SessionError> {
        let raw: Option<(String, String, i64)> = FIND_SESSION_SCRIPT
            .key(self.key_for_user(user_id))
            .arg(session_key_hash)
            .invoke_async(&mut *self.client)
            .await
            .map_err(RedisError::RawError)?;
        raw.map(|(info, user, expires_at_ms)| {
            let info =
                serde_json::from_str(&info).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
            let user =
                serde_json::from_str(&user).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
            create_session(user_id, session_key_hash.to_string(), info, user, expires_at_ms)
        })
        .transpose()
    }

    #[instrument(level = "info", skip_all, fields(user_id = %identity.id))]
    async fn update_session_user_by_hash(
        &mut self,
        session_key_hash: &str,
        identity: &Identity,
        roles: &[String],
        is_linked: bool,
    ) -> Result<Option<Session>, SessionError> {
        let user = RedisSessionUser {
            name: identity.name.clone(),
            is_email_confirmed: identity.is_email_confirmed,
            is_linked,
            roles: roles.to_vec(),
        };
        let expires_at_ms: Option<i64> = UPDATE_USER_SCRIPT
            .key(self.key_for_user(identity.id))
            .arg(session_key_hash)
            .arg(serde_json::to_string(&user).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?)
            .arg(self.ttl_session)
            .invoke_async(&mut *self.client)
            .await
            .map_err(RedisError::RawError)?;
        let Some(expires_at_ms) = expires_at_ms else {
            return Ok(None);
        };
        let info = self
            .find_session_by_hash(identity.id, session_key_hash)
            .await?
            .ok_or(SessionError::InvalidKey)?
            .info;
        let info = RedisSessionInfo {
            created_at: info.created_at,
            fingerprint: info.fingerprint,
            agent: info.site_info.agent,
            country: info.site_info.country,
            region: info.site_info.region,
            city: info.site_info.city,
        };
        create_session(identity.id, session_key_hash.to_string(), info, user, expires_at_ms).map(Some)
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn delete_session_by_hash(&mut self, user_id: Uuid, session_key_hash: &str) -> Result<(), SessionError> {
        let key = self.key_for_user(user_id);
        let _: i32 = self
            .client
            .hdel(
                key,
                &[
                    format!("{session_key_hash}:info"),
                    format!("{session_key_hash}:user"),
                    format!("{session_key_hash}:expires_at"),
                ],
            )
            .await
            .map_err(RedisError::RawError)?;
        Ok(())
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn delete_all_sessions_by_user(&mut self, user_id: Uuid) -> Result<(), SessionError> {
        let key = self.key_for_user(user_id);
        let _: i32 = self.client.del(key).await.map_err(RedisError::RawError)?;
        Ok(())
    }
}
