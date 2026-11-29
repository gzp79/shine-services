use chrono::{Duration, Utc};
use shine_infra::{
    db::redis::create_redis_pool,
    session::{SessionKey, SessionStore},
    web::TEST_STAGE,
};
use shine_infra_testing::db::redis::get_redis_cns_direct;
use shine_test::test;
use uuid::Uuid;

#[test(serial = "session-store")]
async fn current_user_lookup_does_not_extend_redis_expiry() {
    let redis = create_redis_pool(TEST_STAGE, &get_redis_cns_direct()).await.unwrap();
    let store = SessionStore::new(None, &"A".repeat(86), "", redis.clone()).unwrap();
    let user_id = Uuid::new_v4();
    let session_key = SessionKey::from_hex("0123456789abcdef0123456789abcdef").unwrap();
    let key_hash = session_key.key_hash();
    let user_key = format!("session:{{{:02x}}}:{}", user_id.as_bytes()[0] % 64, user_id.as_simple());
    let expires_at = Utc::now() + Duration::seconds(600);
    let info = serde_json::json!({
        "createdAt": Utc::now(),
        "fingerprint": "test-fingerprint",
        "agent": "test-agent",
        "country": "US",
        "region": null,
        "city": null
    });
    let user = serde_json::json!({
        "name": "test-user",
        "isEmailConfirmed": true,
        "isLinked": false,
        "roles": []
    });
    let mut connection = redis.get().await.unwrap();
    let _: () = redis::cmd("DEL")
        .arg(&user_key)
        .query_async(&mut *connection)
        .await
        .unwrap();
    let _: () = redis::cmd("HSET")
        .arg(&user_key)
        .arg(format!("{key_hash}:info"))
        .arg(info.to_string())
        .arg(format!("{key_hash}:user"))
        .arg(user.to_string())
        .arg(format!("{key_hash}:expires_at"))
        .arg(expires_at.timestamp_millis())
        .query_async(&mut *connection)
        .await
        .unwrap();
    let _: () = redis::cmd("PEXPIRE")
        .arg(&user_key)
        .arg(600_000)
        .query_async(&mut *connection)
        .await
        .unwrap();

    let session = store.get_current_user(user_id, session_key).await.unwrap();
    let stored_expiry: i64 = redis::cmd("HGET")
        .arg(&user_key)
        .arg(format!("{key_hash}:expires_at"))
        .query_async(&mut *connection)
        .await
        .unwrap();

    assert_eq!(stored_expiry, expires_at.timestamp_millis());
    assert_eq!(session.session_end.timestamp_millis(), expires_at.timestamp_millis());
    assert_eq!(session.name, "test-user");
    assert!(session.roles.is_empty());

    let _: () = redis::cmd("DEL")
        .arg(&user_key)
        .query_async(&mut *connection)
        .await
        .unwrap();
}
