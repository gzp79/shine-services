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
use shine_infra_testing::db::redis::get_redis_cns;
use shine_test::test;
use uuid::Uuid;

async fn create_db(scope: &str) -> impl SessionDb {
    let cns = get_redis_cns();
    let redis = db::redis::create_redis_pool(TEST_STAGE, cns.as_str()).await.unwrap();
    RedisSessionDb::new(&redis, format!("{scope}_"), Duration::seconds(1000))
        .await
        .unwrap()
}

#[test]
async fn create_get_remove() {
    let scope = &Uuid::new_v4().to_string()[..5];
    tracing::debug!("test scope: {scope}");
    let session_manager = SessionService::new(create_db(scope).await);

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
        "{scope}_session:{{{:02x}}}:{}",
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
    let scope = &Uuid::new_v4().to_string()[..5];
    tracing::debug!("test scope: {scope}");
    let session_manager = SessionService::new(create_db(scope).await);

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
    let scope = &Uuid::new_v4().to_string()[..5];
    tracing::debug!("test scope: {scope}");
    let session_manager = SessionService::new(create_db(scope).await);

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
    let scope = &Uuid::new_v4().to_string()[..5];
    tracing::debug!("test scope: {scope}");
    let session_manager = SessionService::new(create_db(scope).await);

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
    let scope = &Uuid::new_v4().to_string()[..5];
    let db = create_db(scope).await;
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
        Utc::now(),
        key_hash.clone(),
        "fp".into(),
        &site_info,
        &identity,
        vec![],
        false,
    )
    .await
    .unwrap();

    let mut other = identity.clone();
    other.name = "second".into();
    let conflict = ctx
        .store_session(
            Utc::now(),
            key_hash.clone(),
            "fp".into(),
            &site_info,
            &other,
            vec![],
            false,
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
    let scope = &Uuid::new_v4().to_string()[..5];
    let prefix = format!("{scope}_");
    let session_manager = SessionService::new(create_db(scope).await);
    let redis = db::redis::create_redis_pool(TEST_STAGE, &get_redis_cns())
        .await
        .unwrap();
    // URL_SAFE_NO_PAD: 86 'A' chars decode to 64 zero bytes, a valid cookie key for tests.
    let reader = SessionStore::new(None, &"A".repeat(86), &prefix, redis).unwrap();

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
