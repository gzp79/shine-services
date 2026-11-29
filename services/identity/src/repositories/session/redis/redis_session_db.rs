use crate::{
    models::SessionError,
    repositories::session::{redis::RedisSessionBuildError, SessionDb, SessionDbContext},
};
use shine_infra::db::redis::{RedisConnectionPool, RedisError, RedisPooledConnection};
use std::time::Duration;

pub struct RedisSessionDbContext<'c> {
    pub(in crate::repositories::session::redis) client: RedisPooledConnection<'c>,
    pub(in crate::repositories::session::redis) key_prefix: &'c str,
    pub(in crate::repositories::session::redis) ttl_session: i64,
    pub(in crate::repositories::session::redis) max_age_session: i64,
}

impl<'c> SessionDbContext<'c> for RedisSessionDbContext<'c> {}

#[derive(Clone)]
pub struct RedisSessionDb {
    client: RedisConnectionPool,
    key_prefix: String,
    ttl_session: i64,
    max_age_session: i64,
}

impl RedisSessionDb {
    /// `ttl_session` is how long a session lives after its creation or last refresh, `max_age_session` how long
    /// it lives at most since its creation, whatever the refreshes.
    pub async fn new(
        redis: &RedisConnectionPool,
        key_prefix: String,
        ttl_session: Duration,
        max_age_session: Duration,
    ) -> Result<Self, RedisSessionBuildError> {
        let _client = redis.get().await.map_err(RedisError::PoolError)?;
        Ok(Self {
            client: redis.clone(),
            key_prefix,
            ttl_session: i64::try_from(ttl_session.as_secs()).unwrap_or(i64::MAX),
            max_age_session: i64::try_from(max_age_session.as_secs()).unwrap_or(i64::MAX),
        })
    }
}

impl SessionDb for RedisSessionDb {
    async fn create_context(&self) -> Result<impl SessionDbContext<'_>, SessionError> {
        let client = self.client.get().await.map_err(RedisError::PoolError)?;

        Ok(RedisSessionDbContext {
            client,
            key_prefix: &self.key_prefix,
            ttl_session: self.ttl_session,
            max_age_session: self.max_age_session,
        })
    }
}
