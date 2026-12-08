use std::env;

/// The ACL users of the test Redis, defined in `services/docker/redis/users.acl` together with their passwords.
/// A test that exercises production code connects as the user that code runs as in production.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedisUser {
    /// Creates, updates and deletes sessions.
    Identity,
    /// Reads sessions; shared by every service.
    Shine,
    /// Command inbox and hub registry.
    Builder,
}

impl RedisUser {
    fn credentials(self) -> (&'static str, &'static str) {
        match self {
            RedisUser::Identity => ("identity", "identity-dev"),
            RedisUser::Shine => ("shine", "shine-dev"),
            RedisUser::Builder => ("builder", "builder-dev"),
        }
    }
}

/// The connection string of the service under test. Panics if `SHINE_TEST_REDIS_CNS` is not set.
pub fn get_redis_cns() -> String {
    env::var("SHINE_TEST_REDIS_CNS").expect("SHINE_TEST_REDIS_CNS must be set")
}

/// The connection string for the test to inspect and damage data directly, bypassing any fault
/// injecting proxy. Falls back to [`get_redis_cns`] if `SHINE_TEST_REDIS_CNS_DIRECT` is not set.
pub fn get_redis_cns_direct() -> String {
    env::var("SHINE_TEST_REDIS_CNS_DIRECT").unwrap_or_else(|_| {
        tracing::warn!("Missing SHINE_TEST_REDIS_CNS_DIRECT, falling back to upstream");
        get_redis_cns()
    })
}

/// [`get_redis_cns`] as the given ACL user.
pub fn get_redis_cns_as(user: RedisUser) -> String {
    with_user(&get_redis_cns(), user)
}

/// [`get_redis_cns_direct`] as the given ACL user.
pub fn get_redis_cns_direct_as(user: RedisUser) -> String {
    with_user(&get_redis_cns_direct(), user)
}

fn with_user(cns: &str, user: RedisUser) -> String {
    let rest = cns
        .strip_prefix("redis://")
        .unwrap_or_else(|| panic!("the test Redis connection string must start with redis://"));
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    assert!(
        !authority.contains('@'),
        "the test Redis connection string already carries credentials"
    );
    let (name, password) = user.credentials();
    format!("redis://{name}:{password}@{rest}")
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn credentials_go_in_front_of_the_host() {
        assert_eq!(
            with_user("redis://localhost:6379", RedisUser::Shine),
            "redis://shine:shine-dev@localhost:6379"
        );
        assert_eq!(
            with_user("redis://redis.mockbox.foo:6379?timeout=300", RedisUser::Builder),
            "redis://builder:builder-dev@redis.mockbox.foo:6379?timeout=300"
        );
    }

    #[test]
    #[should_panic(expected = "already carries credentials")]
    fn a_connection_string_with_credentials_is_refused() {
        with_user("redis://user:pw@localhost:6379", RedisUser::Identity);
    }
}
