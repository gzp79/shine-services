use super::*;
use crate::{
    models::{Identity, IdentityKind, Session, SessionError},
    repositories::session::{redis::RedisSessionDb, SessionDb, Sessions},
    services::SessionService,
};
use chrono::{Duration, Utc};
use ring::rand::SystemRandom;
use shine_infra::{
    db,
    session::{SessionKey, SessionStore, UserSessionError},
    web::{
        extracts::{ClientFingerprint, SiteInfo},
        TEST_STAGE,
    },
};
use shine_infra_testing::db::redis::{get_redis_cns, get_redis_cns_as, RedisUser};
use shine_test::test;
use uuid::Uuid;

async fn create_db_with(ttl_seconds: u64, max_age_seconds: u64) -> impl SessionDb {
    let cns = get_redis_cns_as(RedisUser::Identity);
    let redis = db::redis::create_redis_pool(TEST_STAGE, cns.as_str()).await.unwrap();
    RedisSessionDb::new(
        &redis,
        String::new(),
        std::time::Duration::from_secs(ttl_seconds),
        std::time::Duration::from_secs(max_age_seconds),
    )
    .await
    .unwrap()
}

async fn create_db() -> impl SessionDb {
    create_db_with(1000, 100_000).await
}

fn test_site_info() -> SiteInfo {
    SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    }
}

/// Sets (or removes with `None`) the `created_at` epoch milliseconds of a stored session, the way a test controls
/// the creation time that the store takes from the Redis clock.
async fn set_stored_created_at(user_id: Uuid, session_key: &SessionKey, created_at_ms: Option<i64>) {
    let cns = get_redis_cns_as(RedisUser::Identity);
    let redis = db::redis::create_redis_pool(TEST_STAGE, cns.as_str()).await.unwrap();
    let mut connection = redis.get().await.unwrap();
    let hash_key = format!("session:{{{:02x}}}:{}", user_id.as_bytes()[0] % 64, user_id.as_simple());
    let field = format!("{}:created_at", session_key.key_hash());
    match created_at_ms {
        Some(created_at_ms) => {
            let _: i64 = redis::cmd("HSET")
                .arg(&hash_key)
                .arg(&field)
                .arg(created_at_ms)
                .query_async(&mut *connection)
                .await
                .unwrap();
        }
        None => {
            let _: i64 = redis::cmd("HDEL")
                .arg(&hash_key)
                .arg(&field)
                .query_async(&mut *connection)
                .await
                .unwrap();
        }
    }
}

#[test]
async fn the_creation_time_comes_from_the_store_clock_as_epoch() {
    let session_manager = SessionService::new(create_db().await);
    let identity = test_identity();
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();

    let (session, key) = session_manager
        .create(&identity, vec![], false, &fingerprint, &test_site_info())
        .await
        .unwrap();
    // the clocks of the test and of Redis are the same machine's, they only differ by the latency
    assert!((Utc::now() - session.info.created_at).num_seconds().abs() < 5);

    let created_at_ms = 1_700_000_000_123;
    set_stored_created_at(identity.id, &key, Some(created_at_ms)).await;
    let found = session_manager.find(identity.id, &key).await.unwrap().unwrap();
    assert_eq!(created_at_ms, found.info.created_at.timestamp_millis());
    let listed = session_manager.find_all(identity.id).await.unwrap();
    assert_eq!(created_at_ms, listed[0].info.created_at.timestamp_millis());

    session_manager.remove_all(identity.id).await.unwrap();
}

#[test]
async fn a_session_without_a_stored_creation_time_is_purged() {
    let session_manager = SessionService::new(create_db().await);
    let identity = test_identity();
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();

    let (_, key) = session_manager
        .create(&identity, vec![], false, &fingerprint, &test_site_info())
        .await
        .unwrap();
    set_stored_created_at(identity.id, &key, None).await;

    assert!(session_manager.find(identity.id, &key).await.unwrap().is_none());
    assert!(session_manager.find_all(identity.id).await.unwrap().is_empty());

    session_manager.remove_all(identity.id).await.unwrap();
}

#[test]
async fn create_over_the_limit_revokes_the_session_expiring_first() {
    let session_manager = SessionService::new(create_db().await);
    let max_sessions = MAX_SESSIONS_PER_USER;

    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };

    let mut keys = Vec::new();
    for _ in 0..=max_sessions {
        let (_, key) = session_manager
            .create(&identity, vec![], false, &fingerprint, &site_info)
            .await
            .unwrap();
        keys.push(key);
        // expiries are in milliseconds, keep the creations apart to have a clear order
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }

    assert!(session_manager.find(identity.id, &keys[0]).await.unwrap().is_none());
    for key in &keys[1..] {
        assert!(session_manager.find(identity.id, key).await.unwrap().is_some());
    }
    assert_eq!(max_sessions, session_manager.find_all(identity.id).await.unwrap().len());

    session_manager.remove_all(identity.id).await.unwrap();
}

#[test]
async fn create_get_remove() {
    let session_manager = SessionService::new(create_db().await);

    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let roles = vec!["R1".into(), "R2".into()];
    let is_linked = true;
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };

    tracing::info!("Creating a new session...");
    let (session, session_key) = session_manager
        .create(&identity, roles.clone(), is_linked, &fingerprint, &site_info)
        .await
        .unwrap();
    tracing::debug!("session: {session:#?}");
    let raw_redis = db::redis::create_redis_pool(TEST_STAGE, &get_redis_cns())
        .await
        .unwrap();
    let mut redis_connection = raw_redis.get().await.unwrap();
    let hash_key = format!(
        "session:{{{:02x}}}:{}",
        identity.id.as_bytes()[0] % 64,
        identity.id.as_simple()
    );
    let session_fields: Vec<String> = redis::cmd("HKEYS")
        .arg(&hash_key)
        .query_async(&mut *redis_connection)
        .await
        .unwrap();
    assert!(session_fields.contains(&format!("{}:info", session.info.key_hash)));
    assert!(session_fields.contains(&format!("{}:user", session.info.key_hash)));
    assert!(session_fields.contains(&format!("{}:expires_at", session.info.key_hash)));
    assert_eq!(identity.id, session.info.user_id);
    assert_eq!(fingerprint.as_str(), session.info.fingerprint);
    assert_eq!(identity.name, session.user.name);
    assert_eq!(roles, session.user.roles);
    assert_eq!(is_linked, session.user.is_linked);

    tracing::info!("Finding the session...");
    let found_session = session_manager
        .find(identity.id, &session_key)
        .await
        .unwrap()
        .expect("Session should have been found");
    tracing::debug!("found_session: {found_session:#?}");
    assert_eq!(session.info.key_hash, found_session.info.key_hash);
    assert_eq!(identity.id, found_session.info.user_id);
    assert_eq!(fingerprint.as_str(), found_session.info.fingerprint);
    assert_eq!(identity.name, found_session.user.name);
    assert_eq!(roles, found_session.user.roles);

    tracing::info!("Remove session...");
    session_manager.remove(identity.id, &session_key).await.unwrap();
    {
        let sessions = session_manager.find_all(identity.id).await.unwrap();
        assert!(
            sessions.is_empty(),
            "without concurrency after remove, no session data shall remain"
        );
    }

    tracing::info!("Finding after remove...");
    let found_session = session_manager.find(identity.id, &session_key).await.unwrap();
    assert!(found_session.is_none());
}

#[test]
async fn update_invalid_key() {
    let session_manager = SessionService::new(create_db().await);

    let random = SystemRandom::new();

    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let roles = vec!["R1".into(), "R2".into()];

    let session: Option<Session> = session_manager
        .update_user_info(&SessionKey::new_random(&random).unwrap(), &identity, &roles, false)
        .await
        .unwrap();
    assert!(session.is_none());
}

#[test]
async fn create_update() {
    let session_manager = SessionService::new(create_db().await);

    let identity1 = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let roles1 = vec!["R1".into(), "Rfix".into()];
    let is_linked1 = false;
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };

    tracing::info!("Creating a new session...");
    let (session, session_key) = session_manager
        .create(&identity1, roles1.clone(), is_linked1, &fingerprint, &site_info)
        .await
        .unwrap();

    tracing::info!("Update session");
    let mut identity2 = identity1.clone();
    identity2.is_email_confirmed = true;
    let roles2 = vec!["Rfix".into(), "R2".into()];
    let is_linked2 = true;
    let updated_session = session_manager
        .update_user_info(&session_key, &identity2, &roles2, is_linked2)
        .await
        .unwrap();
    let updated_session = updated_session.expect("Session should be available");
    assert_eq!(session.info.key_hash, updated_session.info.key_hash);
    assert_eq!(identity2.id, updated_session.info.user_id);
    assert_eq!(fingerprint.as_str(), updated_session.info.fingerprint);
    assert_eq!(session.info.created_at, updated_session.info.created_at);
    assert_eq!(session.info.site_info, updated_session.info.site_info);
    assert_eq!(identity2.name, updated_session.user.name);
    assert_eq!(identity2.is_email_confirmed, updated_session.user.is_email_confirmed);
    assert_eq!(roles2, updated_session.user.roles);
    assert_eq!(is_linked2, updated_session.user.is_linked);

    {
        let found_session = session_manager
            .find(identity2.id, &session_key)
            .await
            .unwrap()
            .expect("Session should have been found");
        tracing::debug!("found_session: {found_session:#?}");
        assert_eq!(session.info.key_hash, found_session.info.key_hash);
        assert_eq!(identity2.id, found_session.info.user_id);
        assert_eq!(fingerprint.as_str(), found_session.info.fingerprint);
        assert_eq!(identity2.name, found_session.user.name);
        assert_eq!(roles2, found_session.user.roles);
    }
}

#[test]
async fn create_many_remove_all() {
    let session_manager = SessionService::new(create_db().await);

    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let roles = vec!["R1".into(), "R2".into()];
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };

    // generate a few sessions for user1
    let mut keys = vec![];
    for _ in 0..10 {
        let (_, session_key) = session_manager
            .create(&identity, roles.clone(), false, &fingerprint, &site_info)
            .await
            .unwrap();
        keys.push(session_key);
    }

    // create a session for another user
    let mut identity2 = identity.clone();
    identity2.id = Uuid::new_v4();
    let (session2, session2_key) = session_manager
        .create(&identity2, roles.clone(), false, &fingerprint, &site_info)
        .await
        .unwrap();

    // delete sessions of user1
    session_manager.remove_all(identity.id).await.unwrap();
    let keys = session_manager.find_all(identity.id).await.unwrap();
    assert!(
        keys.is_empty(),
        "without concurrency after remove, no session data shall remain"
    );

    // check session of user2, it shall not be deleted
    let found_session = session_manager
        .find(identity2.id, &session2_key)
        .await
        .unwrap()
        .expect("Session should have been found");
    assert_eq!(session2.info.key_hash, found_session.info.key_hash);
    assert_eq!(identity2.id, found_session.info.user_id);
}

#[test]
async fn storing_an_existing_key_is_a_conflict_and_keeps_the_first_session() {
    let db = create_db().await;
    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "first".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };
    let key_hash = "ab".repeat(32);

    let mut ctx = db.create_context().await.unwrap();
    ctx.store_session(
        key_hash.clone(),
        "fp".into(),
        &site_info,
        &identity,
        vec![],
        false,
        MAX_SESSIONS_PER_USER,
    )
    .await
    .unwrap();

    let mut other = identity.clone();
    other.name = "second".into();
    let conflict = ctx
        .store_session(
            key_hash.clone(),
            "fp".into(),
            &site_info,
            &other,
            vec![],
            false,
            MAX_SESSIONS_PER_USER,
        )
        .await;
    assert!(matches!(conflict, Err(SessionError::KeyConflict)), "{conflict:?}");

    let kept = ctx
        .find_session_by_hash(identity.id, &key_hash)
        .await
        .unwrap()
        .expect("the first session must survive the conflicting create");
    assert_eq!(kept.user.name, "first");
}

/// The identity writer and the shared read-only reader must agree on the stored format.
#[test]
async fn the_shared_reader_sees_what_identity_writes() {
    let session_manager = SessionService::new(create_db().await);
    let redis = db::redis::create_redis_pool(TEST_STAGE, &get_redis_cns_as(RedisUser::Shine))
        .await
        .unwrap();
    // URL_SAFE_NO_PAD: 86 'A' chars decode to 64 zero bytes, a valid cookie key for tests.
    let reader = SessionStore::new(None, &"A".repeat(86), "", redis).unwrap();

    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: true,
        created: Utc::now(),
    };
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: Some("US".into()),
        region: None,
        city: None,
    };

    // an empty role list must stay a list
    let (session, session_key) = session_manager
        .create(&identity, vec![], true, &fingerprint, &site_info)
        .await
        .unwrap();
    let current = reader.get_current_user(identity.id, session_key).await.unwrap();
    assert_eq!(current.user_id, identity.id);
    assert_eq!(current.name, identity.name);
    assert!(current.is_email_confirmed);
    assert!(current.is_linked);
    assert!(current.roles.is_empty());
    assert_eq!(current.fingerprint, fingerprint.as_str());
    assert_eq!(current.session_start, session.info.created_at);
    assert_eq!(current.session_end, session.expire_at);

    // an update done by identity is what the reader sees
    let roles = vec!["R1".to_string()];
    session_manager
        .update_user_info(&session_key, &identity, &roles, false)
        .await
        .unwrap()
        .expect("session should be open");
    let current = reader.get_current_user(identity.id, session_key).await.unwrap();
    assert_eq!(current.roles, roles);
    assert!(!current.is_linked);

    // a removed session is gone for the reader
    session_manager.remove(identity.id, &session_key).await.unwrap();
    let gone = reader.get_current_user(identity.id, session_key).await;
    assert!(matches!(gone, Err(UserSessionError::SessionExpired)), "{gone:?}");
}

#[test]
async fn updating_the_user_data_keeps_the_session_expiry() {
    let session_manager = SessionService::new(create_db().await);
    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };
    let (session, session_key) = session_manager
        .create(&identity, vec![], false, &fingerprint, &site_info)
        .await
        .unwrap();

    // the expiry has a millisecond resolution, a later update would move it
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let updated = session_manager
        .update_user_info(&session_key, &identity, &["R1".to_string()], true)
        .await
        .unwrap()
        .expect("session should be open");
    assert_eq!(updated.expire_at, session.expire_at);

    let found = session_manager
        .find(identity.id, &session_key)
        .await
        .unwrap()
        .expect("session should be open");
    assert_eq!(found.expire_at, session.expire_at);
    assert_eq!(found.user.roles, vec!["R1".to_string()]);
}

#[test]
async fn refreshing_extends_the_session_and_rewrites_the_user_data() {
    let session_manager = SessionService::new(create_db().await);
    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: Some("US".into()),
        region: None,
        city: None,
    };
    let (session, session_key) = session_manager
        .create(&identity, vec![], false, &fingerprint, &site_info)
        .await
        .unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let mut renamed = identity.clone();
    renamed.name = "renamed".into();
    let roles = vec!["R1".to_string()];
    let refreshed = session_manager
        .refresh(&session_key, &renamed, &roles, true)
        .await
        .unwrap()
        .expect("session should be open");

    assert!(refreshed.expire_at > session.expire_at);
    assert_eq!(refreshed.user.name, "renamed");
    assert_eq!(refreshed.user.roles, roles);
    assert!(refreshed.user.is_linked);
    // what describes the session itself stays
    assert_eq!(refreshed.info.created_at, session.info.created_at);
    assert_eq!(refreshed.info.fingerprint, session.info.fingerprint);
    assert_eq!(refreshed.info.site_info, session.info.site_info);

    let found = session_manager.find(identity.id, &session_key).await.unwrap().unwrap();
    assert_eq!(found.expire_at, refreshed.expire_at);
    assert_eq!(found.user.roles, roles);
}

#[test]
async fn refreshing_does_not_resurrect_a_removed_session() {
    let session_manager = SessionService::new(create_db().await);
    let identity = Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    };
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };
    let (_, session_key) = session_manager
        .create(&identity, vec![], false, &fingerprint, &site_info)
        .await
        .unwrap();
    session_manager.remove(identity.id, &session_key).await.unwrap();

    let refreshed = session_manager
        .refresh(&session_key, &identity, &[], false)
        .await
        .unwrap();
    assert!(refreshed.is_none());
    assert!(session_manager.find(identity.id, &session_key).await.unwrap().is_none());
}

fn test_identity() -> Identity {
    Identity {
        id: Uuid::new_v4(),
        kind: IdentityKind::User,
        name: "user".into(),
        email: None,
        is_email_confirmed: false,
        created: Utc::now(),
    }
}

async fn create_session_for(
    session_manager: &SessionService<impl SessionDb>,
    identity: &Identity,
) -> (Session, SessionKey) {
    let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };
    session_manager
        .create(identity, vec![], false, &fingerprint, &site_info)
        .await
        .unwrap()
}

#[test]
async fn a_session_ends_at_the_max_age_even_with_a_longer_lifetime() {
    let session_manager = SessionService::new(create_db_with(1000, 1).await);
    let identity = test_identity();
    let (session, session_key) = create_session_for(&session_manager, &identity).await;
    assert!(
        session.expire_at < Utc::now() + Duration::seconds(5),
        "the cap, not the lifetime, is the end"
    );

    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    assert!(session_manager.find(identity.id, &session_key).await.unwrap().is_none());
    assert!(session_manager
        .refresh(&session_key, &identity, &[], false)
        .await
        .unwrap()
        .is_none());
}

#[test]
async fn refreshing_cannot_move_the_expiry_past_the_max_age() {
    // the lifetime ends one second before the cap; a refresh after 1.5 s would reach 0.5 s past the cap
    let session_manager = SessionService::new(create_db_with(2, 3).await);
    let identity = test_identity();
    let (session, session_key) = create_session_for(&session_manager, &identity).await;

    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let refreshed = session_manager
        .refresh(&session_key, &identity, &[], false)
        .await
        .unwrap()
        .expect("session should be open");
    assert_eq!(refreshed.expire_at - session.expire_at, Duration::milliseconds(1000));

    tokio::time::sleep(std::time::Duration::from_millis(1700)).await;
    assert!(session_manager.find(identity.id, &session_key).await.unwrap().is_none());
}

#[test]
async fn refreshing_a_session_without_a_max_age_is_refused() {
    let session_manager = SessionService::new(create_db().await);
    let identity = test_identity();
    let (_, session_key) = create_session_for(&session_manager, &identity).await;

    // a session without its cap must not become immortal through refreshes
    let redis = db::redis::create_redis_pool(TEST_STAGE, &get_redis_cns())
        .await
        .unwrap();
    let hash_key = format!(
        "session:{{{:02x}}}:{}",
        identity.id.as_bytes()[0] % 64,
        identity.id.as_simple()
    );
    let removed: i64 = redis::cmd("HDEL")
        .arg(&hash_key)
        .arg(format!("{}:max_expires_at", session_key.key_hash()))
        .query_async(&mut *redis.get().await.unwrap())
        .await
        .unwrap();
    assert_eq!(removed, 1);

    let refreshed = session_manager
        .refresh(&session_key, &identity, &[], false)
        .await
        .unwrap();
    assert!(refreshed.is_none());
    assert!(session_manager.find(identity.id, &session_key).await.unwrap().is_none());
}

#[test]
async fn refreshing_an_expired_session_fails_and_removes_its_entry() {
    let short_session_manager = SessionService::new(create_db_with(1, 100).await);
    let long_session_manager = SessionService::new(create_db_with(1000, 100_000).await);
    let identity = test_identity();
    let (_, expiring_key) = create_session_for(&short_session_manager, &identity).await;
    // a longer living session of the same user keeps the user's hash, and with it the expired entry, in the store
    let (_, living_key) = create_session_for(&long_session_manager, &identity).await;

    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let refreshed = short_session_manager
        .refresh(&expiring_key, &identity, &[], false)
        .await
        .unwrap();
    assert!(refreshed.is_none());

    let redis = db::redis::create_redis_pool(TEST_STAGE, &get_redis_cns())
        .await
        .unwrap();
    let hash_key = format!(
        "session:{{{:02x}}}:{}",
        identity.id.as_bytes()[0] % 64,
        identity.id.as_simple()
    );
    let mut connection = redis.get().await.unwrap();
    let expired_entry: i64 = redis::cmd("HEXISTS")
        .arg(&hash_key)
        .arg(format!("{}:info", expiring_key.key_hash()))
        .query_async(&mut *connection)
        .await
        .unwrap();
    assert_eq!(expired_entry, 0, "the refresh removes the entry it found expired");

    // the other session is untouched
    assert!(long_session_manager
        .find(identity.id, &living_key)
        .await
        .unwrap()
        .is_some());
}

#[test]
async fn creating_a_session_removes_the_expired_entries_of_the_user() {
    let short_session_manager = SessionService::new(create_db_with(1, 100).await);
    let long_session_manager = SessionService::new(create_db_with(1000, 100_000).await);
    let identity = test_identity();
    create_session_for(&short_session_manager, &identity).await;
    // a longer living session of the same user keeps the user's hash, and with it the expired entry, in the store
    let (_, living_key) = create_session_for(&long_session_manager, &identity).await;

    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let (_, new_key) = create_session_for(&long_session_manager, &identity).await;

    // five fields per session: only the two live sessions are left
    let redis = db::redis::create_redis_pool(TEST_STAGE, &get_redis_cns())
        .await
        .unwrap();
    let hash_key = format!(
        "session:{{{:02x}}}:{}",
        identity.id.as_bytes()[0] % 64,
        identity.id.as_simple()
    );
    let fields: i64 = redis::cmd("HLEN")
        .arg(&hash_key)
        .query_async(&mut *redis.get().await.unwrap())
        .await
        .unwrap();
    assert_eq!(fields, 10, "the expired entry is removed by the create");
    for key in [&living_key, &new_key] {
        assert!(long_session_manager.find(identity.id, key).await.unwrap().is_some());
    }
}

#[test]
async fn storing_an_existing_key_is_a_conflict_even_when_the_session_expired() {
    // an expired entry stays in the user's hash until something prunes it, and a longer living session of the
    // same user keeps that hash alive; create never overwrites an entry
    let short_db = create_db_with(1, 100).await;
    let long_db = create_db_with(1000, 100_000).await;
    let identity = test_identity();
    let site_info = SiteInfo {
        agent: "test".into(),
        country: None,
        region: None,
        city: None,
    };
    let key_hash = "cd".repeat(32);

    let mut ctx = short_db.create_context().await.unwrap();
    ctx.store_session(
        key_hash.clone(),
        "fp".into(),
        &site_info,
        &identity,
        vec![],
        false,
        MAX_SESSIONS_PER_USER,
    )
    .await
    .unwrap();
    long_db
        .create_context()
        .await
        .unwrap()
        .store_session(
            "ef".repeat(32),
            "fp".into(),
            &site_info,
            &identity,
            vec![],
            false,
            MAX_SESSIONS_PER_USER,
        )
        .await
        .unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let conflict = ctx
        .store_session(
            key_hash.clone(),
            "fp".into(),
            &site_info,
            &identity,
            vec![],
            false,
            MAX_SESSIONS_PER_USER,
        )
        .await;
    assert!(matches!(conflict, Err(SessionError::KeyConflict)), "{conflict:?}");
}
