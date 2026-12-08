use crate::{
    models::{Identity, Session, SessionError, SessionInfo, SessionUser},
    repositories::session::{redis::RedisSessionDbContext, Sessions},
};
use chrono::{DateTime, TimeZone, Utc};
use redis::{AsyncCommands, Script};
use serde::{Deserialize, Serialize};
use shine_infra::{db::redis::RedisError, web::extracts::SiteInfo};
use std::sync::LazyLock;
use tracing::instrument;
use uuid::Uuid;

// Create a new sessions and enforce the count limit per user by removing the oldest sessions if necessary.
static CREATE_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local hash = KEYS[1]
local field = ARGV[1]
local expiry_field = field .. ':expires_at'
local max_field = field .. ':max_expires_at'
-- a session key is never reused, not even by an expired entry that was not pruned yet
if redis.call('HEXISTS', hash, field .. ':info') == 1 then return nil end
-- the user's entries that are over are removed here, so abandoned sessions cannot pile up
local values = redis.call('HGETALL', hash)
local live = {}
for i = 1, #values, 2 do
    if string.sub(values[i], -11) == ':expires_at' then
        local other = string.sub(values[i], 1, #values[i] - 11)
        local expiry = tonumber(values[i + 1])
        if expiry <= now_ms then
            redis.call('HDEL', hash, other .. ':info', other .. ':user', values[i], other .. ':max_expires_at', other .. ':created_at')
        else
            live[#live + 1] = {other, expiry}
        end
    end
end
-- the user keeps a bounded number of sessions: the ones that expire first (the least recently refreshed) make room
-- for the new one, their owners are logged out silently
local excess = #live - tonumber(ARGV[6]) + 1
if excess > 0 then
    table.sort(live, function(a, b) return a[2] < b[2] end)
    for i = 1, excess do
        local other = live[i][1]
        redis.call('HDEL', hash, other .. ':info', other .. ':user', other .. ':expires_at', other .. ':max_expires_at', other .. ':created_at')
    end
end
local max_expiry = now_ms + tonumber(ARGV[5]) * 1000
local new_expiry = math.min(now_ms + tonumber(ARGV[4]) * 1000, max_expiry)
redis.call('HSET', hash,
    field .. ':info', ARGV[2],
    field .. ':user', ARGV[3],
    expiry_field, new_expiry,
    max_field, max_expiry,
    field .. ':created_at', now_ms)
local life = new_expiry - now_ms
if redis.call('PTTL', hash) < life then redis.call('PEXPIRE', hash, life) end
return {new_expiry, now_ms}
"#,
    )
});

static UPDATE_USER_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local hash = KEYS[1]
local field = ARGV[1]
local expiry_field = field .. ':expires_at'
local expiry = tonumber(redis.call('HGET', hash, expiry_field))
local created = tonumber(redis.call('HGET', hash, field .. ':created_at'))
local info = redis.call('HGET', hash, field .. ':info')
if not expiry or expiry <= now_ms or not info or not created then
    redis.call('HDEL', hash, field .. ':info', field .. ':user', expiry_field, field .. ':max_expires_at', field .. ':created_at')
    return nil
end
redis.call('HSET', hash, field .. ':user', ARGV[2])
return {info, expiry, created}
"#,
    )
});

// Like the update, and it starts the lifetime again: the only script that moves an expiry of an existing session.
static REFRESH_SESSION_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local hash = KEYS[1]
local field = ARGV[1]
local expiry_field = field .. ':expires_at'
local max_field = field .. ':max_expires_at'
local expiry = tonumber(redis.call('HGET', hash, expiry_field))
local max_expiry = tonumber(redis.call('HGET', hash, max_field))
local created = tonumber(redis.call('HGET', hash, field .. ':created_at'))
local info = redis.call('HGET', hash, field .. ':info')
-- a session without its cap cannot be proven to be within its maximum age: refuse it, as an expired one
if not expiry or expiry <= now_ms or not info or not max_expiry or not created then
    redis.call('HDEL', hash, field .. ':info', field .. ':user', expiry_field, max_field, field .. ':created_at')
    return nil
end
expiry = math.min(now_ms + tonumber(ARGV[3]) * 1000, max_expiry)
redis.call('HSET', hash, field .. ':user', ARGV[2], expiry_field, expiry)
local life = expiry - now_ms
if redis.call('PTTL', hash) < life then redis.call('PEXPIRE', hash, life) end
return {info, expiry, created}
"#,
    )
});

static FIND_SESSION_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r#"
local now = redis.call('TIME')
local now_ms = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
local hash = KEYS[1]
local field = ARGV[1]
local info = redis.call('HGET', hash, field .. ':info')
local user = redis.call('HGET', hash, field .. ':user')
local expiry = tonumber(redis.call('HGET', hash, field .. ':expires_at'))
local created = tonumber(redis.call('HGET', hash, field .. ':created_at'))
if not info or not user or not expiry or not created or expiry <= now_ms then return nil end
return {info, user, expiry, created}
"#,
    )
});

static LIST_SESSIONS_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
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
            redis.call('HDEL', hash, field .. ':info', field .. ':user', expiry_field, field .. ':max_expires_at', field .. ':created_at')
        else
            local info = redis.call('HGET', hash, field .. ':info')
            local user = redis.call('HGET', hash, field .. ':user')
            local created = tonumber(redis.call('HGET', hash, field .. ':created_at'))
            if info and user and created then
                table.insert(sessions, {field, info, user, expiry, created})
            else
                redis.call('HDEL', hash, field .. ':info', field .. ':user', expiry_field, field .. ':max_expires_at', field .. ':created_at')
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

fn create_session_info(
    user_id: Uuid,
    key_hash: String,
    info: RedisSessionInfo,
    created_at: DateTime<Utc>,
) -> SessionInfo {
    SessionInfo {
        created_at,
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
    created_at_ms: i64,
    expires_at_ms: i64,
) -> Result<Session, SessionError> {
    let created_at = Utc
        .timestamp_millis_opt(created_at_ms)
        .single()
        .ok_or(SessionError::InvalidKey)?;
    let expires_at = Utc
        .timestamp_millis_opt(expires_at_ms)
        .single()
        .ok_or(SessionError::InvalidKey)?;
    Ok(Session {
        info: create_session_info(user_id, key_hash, info, created_at),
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

    /// Runs a script that rewrites the user data of an open session. The script returns the stored metadata too:
    /// a second read could find the session deleted in between.
    async fn rewrite_user_data(
        &mut self,
        script: &Script,
        session_key_hash: &str,
        identity: &Identity,
        roles: &[String],
        is_linked: bool,
        ttl_seconds: Option<i64>,
    ) -> Result<Option<Session>, SessionError> {
        let user = RedisSessionUser {
            name: identity.name.clone(),
            is_email_confirmed: identity.is_email_confirmed,
            is_linked,
            roles: roles.to_vec(),
        };
        let mut invocation = script.key(self.key_for_user(identity.id));
        invocation
            .arg(session_key_hash)
            .arg(serde_json::to_string(&user).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?);
        if let Some(ttl_seconds) = ttl_seconds {
            invocation.arg(ttl_seconds);
        }
        let rewritten: Option<(String, i64, i64)> = invocation
            .invoke_async(&mut *self.client)
            .await
            .map_err(RedisError::RawError)?;
        let Some((info, expires_at_ms, created_at_ms)) = rewritten else {
            return Ok(None);
        };
        let info = serde_json::from_str(&info).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
        create_session(
            identity.id,
            session_key_hash.to_string(),
            info,
            user,
            created_at_ms,
            expires_at_ms,
        )
        .map(Some)
    }

    async fn list_sessions(&mut self, user_id: Uuid) -> Result<Vec<Session>, SessionError> {
        let raw: Vec<(String, String, String, i64, i64)> = LIST_SESSIONS_SCRIPT
            .key(self.key_for_user(user_id))
            .invoke_async(&mut *self.client)
            .await
            .map_err(RedisError::RawError)?;
        raw.into_iter()
            .map(|(key_hash, info, user, expires_at_ms, created_at_ms)| {
                let info =
                    serde_json::from_str(&info).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
                let user =
                    serde_json::from_str(&user).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
                create_session(user_id, key_hash, info, user, created_at_ms, expires_at_ms)
            })
            .collect()
    }
}

impl Sessions for RedisSessionDbContext<'_> {
    #[instrument(level = "info", skip_all, fields(user_id = %identity.id))]
    async fn store_session(
        &mut self,
        session_key_hash: String,
        fingerprint: String,
        site_info: &SiteInfo,
        identity: &Identity,
        roles: Vec<String>,
        is_linked: bool,
        max_sessions: usize,
    ) -> Result<Session, SessionError> {
        let key = self.key_for_user(identity.id);
        let info = RedisSessionInfo {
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
        let created: Option<(i64, i64)> = CREATE_SCRIPT
            .key(key)
            .arg(&session_key_hash)
            .arg(serde_json::to_string(&info).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?)
            .arg(serde_json::to_string(&user).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?)
            .arg(self.ttl_session)
            .arg(self.max_age_session)
            .arg(max_sessions)
            .invoke_async(&mut *self.client)
            .await
            .map_err(RedisError::RawError)?;
        let Some((expires_at_ms, created_at_ms)) = created else {
            tracing::warn!("Session key conflict, user:[{}]", identity.id);
            return Err(SessionError::KeyConflict);
        };
        create_session(identity.id, session_key_hash, info, user, created_at_ms, expires_at_ms)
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
        let raw: Option<(String, String, i64, i64)> = FIND_SESSION_SCRIPT
            .key(self.key_for_user(user_id))
            .arg(session_key_hash)
            .invoke_async(&mut *self.client)
            .await
            .map_err(RedisError::RawError)?;
        raw.map(|(info, user, expires_at_ms, created_at_ms)| {
            let info =
                serde_json::from_str(&info).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
            let user =
                serde_json::from_str(&user).map_err(|err| SessionError::from(RedisError::RawError(err.into())))?;
            create_session(
                user_id,
                session_key_hash.to_string(),
                info,
                user,
                created_at_ms,
                expires_at_ms,
            )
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
        self.rewrite_user_data(&UPDATE_USER_SCRIPT, session_key_hash, identity, roles, is_linked, None)
            .await
    }

    #[instrument(level = "info", skip_all, fields(user_id = %identity.id))]
    async fn refresh_session_by_hash(
        &mut self,
        session_key_hash: &str,
        identity: &Identity,
        roles: &[String],
        is_linked: bool,
    ) -> Result<Option<Session>, SessionError> {
        let ttl_seconds = Some(self.ttl_session);
        self.rewrite_user_data(
            &REFRESH_SESSION_SCRIPT,
            session_key_hash,
            identity,
            roles,
            is_linked,
            ttl_seconds,
        )
        .await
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
                    format!("{session_key_hash}:max_expires_at"),
                    format!("{session_key_hash}:created_at"),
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
