use ring::rand::SystemRandom;
use shine_infra::session::SessionKey;
use shine_infra_testing::db::redis::TestRedis;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// User sessions as the hub's session check sees them.
pub struct TestSession;

impl TestSession {
    pub fn new_random_key() -> SessionKey {
        SessionKey::new_random(&SystemRandom::new()).unwrap()
    }

    /// Create a valid session for the user and returns the key.
    pub async fn seed(redis: &TestRedis, user_id: Uuid) -> SessionKey {
        let session_key = Self::new_random_key();
        let key_hash = session_key.key_hash();
        let hash_key = format!("session:{{{:02x}}}:{}", user_id.as_bytes()[0] % 64, user_id.as_simple());
        let info = serde_json::json!({
            "fingerprint": "",
            "agent": "test",
            "country": null,
            "region": null,
            "city": null
        });
        let user = serde_json::json!({ "name": "test", "isEmailConfirmed": false, "isLinked": false, "roles": [] });
        let created_at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
        let expires_at = (SystemTime::now() + Duration::from_secs(120))
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let mut conn = redis.direct_pool.get().await.unwrap();
        let _: () = redis::pipe()
            .hset_multiple(
                &hash_key,
                &[
                    (format!("{key_hash}:info"), info.to_string()),
                    (format!("{key_hash}:user"), user.to_string()),
                    (format!("{key_hash}:expires_at"), expires_at.to_string()),
                    (format!("{key_hash}:max_expires_at"), expires_at.to_string()),
                    (format!("{key_hash}:created_at"), created_at.to_string()),
                ],
            )
            .expire(&hash_key, 120)
            .query_async(&mut *conn)
            .await
            .unwrap();
        session_key
    }
}
