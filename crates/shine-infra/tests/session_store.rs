use chrono::{Duration, Utc};
use shine_infra::{
    db::redis::create_redis_pool,
    session::{SessionKey, SessionStore},
    web::TEST_STAGE,
};
use shine_infra_testing::db::redis::{get_redis_cns_direct, get_redis_cns_direct_as, RedisUser};
use shine_test::test;
use uuid::Uuid;

async fn shine_pool() -> shine_infra::db::redis::RedisConnectionPool {
    create_redis_pool(TEST_STAGE, &get_redis_cns_direct_as(RedisUser::Shine))
        .await
        .unwrap()
}

#[test(serial = "session-store")]
async fn the_session_reader_user_cannot_write() {
    let pool = shine_pool().await;
    let mut connection = pool.get().await.unwrap();

    let write: Result<i64, _> = redis::cmd("HSET")
        .arg("session:{00}:never-written")
        .arg("field")
        .arg("value")
        .query_async(&mut *connection)
        .await;
    assert!(write.unwrap_err().to_string().contains("NoPerm"));

    let delete: Result<i64, _> = redis::cmd("DEL")
        .arg("session:{00}:never-written")
        .query_async(&mut *connection)
        .await;
    assert!(delete.unwrap_err().to_string().contains("NoPerm"));

    let foreign_key: Result<Option<String>, _> = redis::cmd("GET")
        .arg("cmd-inbox:some-stream")
        .query_async(&mut *connection)
        .await;
    assert!(foreign_key.unwrap_err().to_string().contains("NoPerm"));
}

// The reader may load and run scripts (its own lookup is one), but a script runs with the ACL of its caller.
#[test(serial = "session-store")]
async fn the_session_reader_user_cannot_write_through_a_script() {
    let key = format!("session:{{00}}:script-write-probe-{}", Uuid::new_v4().simple());
    let write_script = redis::Script::new("return redis.call('HSET', KEYS[1], 'field', 'value')");
    let unrestricted = create_redis_pool(TEST_STAGE, &get_redis_cns_direct()).await.unwrap();
    let mut unrestricted = unrestricted.get().await.unwrap();

    // control: the same script does write for the session writer, so the probe can tell a write from a refusal
    let writer = create_redis_pool(TEST_STAGE, &get_redis_cns_direct_as(RedisUser::Identity))
        .await
        .unwrap();
    let written: i64 = write_script
        .key(&key)
        .invoke_async(&mut *writer.get().await.unwrap())
        .await
        .unwrap();
    assert_eq!(written, 1);
    let _: i64 = redis::cmd("DEL")
        .arg(&key)
        .query_async(&mut *unrestricted)
        .await
        .unwrap();

    let reader = shine_pool().await;
    let refused: Result<i64, _> = write_script
        .key(&key)
        .invoke_async(&mut *reader.get().await.unwrap())
        .await;
    assert!(
        refused.unwrap_err().to_string().contains("can't run this command"),
        "the reader must be refused inside the script"
    );
    let exists: i64 = redis::cmd("EXISTS")
        .arg(&key)
        .query_async(&mut *unrestricted)
        .await
        .unwrap();
    assert_eq!(exists, 0, "nothing may have been written");
}

#[test(serial = "session-store")]
async fn current_user_lookup_does_not_extend_redis_expiry() {
    // the test seeds the session as the unrestricted user, the reader under test connects as its own ACL user
    let redis = create_redis_pool(TEST_STAGE, &get_redis_cns_direct()).await.unwrap();
    let store = SessionStore::new(None, &"A".repeat(86), "", shine_pool().await).unwrap();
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
