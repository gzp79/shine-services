use crate::db::{
    redis::{RedisUser, get_redis_cns, get_redis_cns_as, get_redis_cns_direct, get_redis_cns_direct_as},
    with_params,
};
use shine_infra::{
    db::redis::{RedisConnectionPool, create_redis_pool},
    web::TEST_STAGE,
};

/// Redis pools of a test: `pool` for the code under test (may go through a fault-injecting proxy) and
/// `direct_pool` for the test itself to inspect and damage the data, bypassing any proxy. The direct pool
/// is the unrestricted default user.
#[derive(Clone)]
pub struct TestRedis {
    pub pool: RedisConnectionPool,
    pub direct_pool: RedisConnectionPool,
}

impl TestRedis {
    /// The pool under test connects as the unrestricted default user.
    pub async fn from_env() -> Self {
        Self::builder().connect().await
    }

    pub fn builder() -> TestRedisBuilder {
        TestRedisBuilder::default()
    }

    /// A pool that bypasses any proxy and connects as the given ACL user, for code under test that must keep a
    /// working connection.
    pub async fn direct_pool(user: RedisUser) -> RedisConnectionPool {
        create_redis_pool(TEST_STAGE, &get_redis_cns_direct_as(user))
            .await
            .unwrap()
    }

    /// Deletes the key; returns whether it existed.
    pub async fn del(&self, key: &str) -> bool {
        let mut client = self.direct_pool.get().await.unwrap();
        let deleted: i64 = redis::cmd("DEL").arg(key).query_async(&mut *client).await.unwrap();
        deleted > 0
    }

    /// Sets the expiry of the key; returns whether the key exists.
    pub async fn expire(&self, key: &str, seconds: u64) -> bool {
        let mut client = self.direct_pool.get().await.unwrap();
        let updated: i64 = redis::cmd("EXPIRE")
            .arg(key)
            .arg(seconds)
            .query_async(&mut *client)
            .await
            .unwrap();
        updated > 0
    }

    /// Seconds to the expiry of the key; negative when it has none (-1) or does not exist (-2).
    pub async fn ttl(&self, key: &str) -> i64 {
        let mut client = self.direct_pool.get().await.unwrap();
        redis::cmd("TTL").arg(key).query_async(&mut *client).await.unwrap()
    }
}

/// Settings of the pool under test.
#[derive(Default)]
pub struct TestRedisBuilder {
    user: Option<RedisUser>,
    params: String,
}

impl TestRedisBuilder {
    /// The pool under test connects as the given ACL user instead of the unrestricted default user.
    #[must_use]
    pub fn user(mut self, user: RedisUser) -> Self {
        self.user = Some(user);
        self
    }

    /// Extra connection string parameters for the pool under test, for example short timeouts so that an outage
    /// fails a call soon.
    #[must_use]
    pub fn params(mut self, params: &str) -> Self {
        self.params = params.to_string();
        self
    }

    pub async fn connect(self) -> TestRedis {
        let cns = match self.user {
            Some(user) => get_redis_cns_as(user),
            None => get_redis_cns(),
        };
        let pool = create_redis_pool(TEST_STAGE, &with_params(&cns, &self.params))
            .await
            .unwrap();
        let direct_pool = create_redis_pool(TEST_STAGE, &get_redis_cns_direct()).await.unwrap();
        TestRedis { pool, direct_pool }
    }
}
