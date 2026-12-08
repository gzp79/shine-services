use crate::services::{
    csrf_service::{CsrfConfigError, CsrfPurpose},
    CsrfService,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use chrono::{DateTime, Duration, Utc};
use ring::rand::SystemRandom;
use shine_infra::session::SessionKey;
use shine_test::test;
use uuid::Uuid;

const SECRET: &str = "J6leERkPT8a5xz5d6VlMIBCwUGA9vMA2OxVBcCi6sMBheHQZ474lcGhEhchBxxqz9uahTpur4X6oEqX8DECcXA";
const OTHER_SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const TTL_SECONDS: i64 = 600;

/// The ttl as the service takes it.
fn ttl() -> std::time::Duration {
    Duration::seconds(TTL_SECONDS).to_std().unwrap()
}

fn service() -> CsrfService {
    CsrfService::new(SECRET, "salt-1", ttl()).unwrap()
}

fn new_key() -> SessionKey {
    SessionKey::new_random(&SystemRandom::new()).unwrap()
}

#[test]
fn issued_token_verifies_for_the_same_session() {
    let csrf = service();
    let (user, key) = (Uuid::new_v4(), new_key());

    let issued = csrf.issue(CsrfPurpose::DeleteUser, user, &key);

    assert!(csrf.verify(CsrfPurpose::DeleteUser, user, &key, &issued.token));
    assert_eq!(issued.ttl, TTL_SECONDS as u64);
}

/// The current time in whole seconds, the resolution of the token expiry.
fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap()
}

#[test]
fn token_is_valid_until_its_expiry() {
    let csrf = service();
    let (user, key) = (Uuid::new_v4(), new_key());
    let now = now();
    let issued = csrf.issue_at(CsrfPurpose::DeleteUser, user, &key, now);
    let expires_at = now + Duration::seconds(i64::try_from(issued.ttl).unwrap());

    let verify_at = |at| csrf.verify_at(CsrfPurpose::DeleteUser, user, &key, &issued.token, at);
    assert!(verify_at(now));
    assert!(verify_at(expires_at - Duration::seconds(1)));
    assert!(!verify_at(expires_at), "the expiry is exclusive");
    assert!(!verify_at(expires_at + Duration::days(1)));
}

#[test]
fn expiry_cannot_be_extended() {
    let csrf = service();
    let (user, key) = (Uuid::new_v4(), new_key());
    let now = now();
    let issued = csrf.issue_at(CsrfPurpose::DeleteUser, user, &key, now);
    let expires_at = now + Duration::seconds(i64::try_from(issued.ttl).unwrap());

    // replace the expiry of a valid token with a later one and keep its tag
    let mut raw = B64.decode(&issued.token).unwrap();
    raw[..8].copy_from_slice(&(expires_at + Duration::days(30)).timestamp().to_be_bytes());
    let forged = B64.encode(raw);

    assert!(!csrf.verify_at(CsrfPurpose::DeleteUser, user, &key, &forged, now));
}

#[test]
fn token_is_bound_to_the_session_and_the_purpose() {
    let csrf = service();
    let (user, key) = (Uuid::new_v4(), new_key());
    let token = csrf.issue(CsrfPurpose::DeleteUser, user, &key).token;

    assert!(
        !csrf.verify(CsrfPurpose::DeleteUser, user, &new_key(), &token),
        "other session key"
    );
    assert!(
        !csrf.verify(CsrfPurpose::DeleteUser, Uuid::new_v4(), &key, &token),
        "other user"
    );
}

#[test]
fn token_is_bound_to_the_secrets() {
    let (user, key) = (Uuid::new_v4(), new_key());
    let token = service().issue(CsrfPurpose::DeleteUser, user, &key).token;

    let other_salt = CsrfService::new(SECRET, "salt-2", ttl()).unwrap();
    assert!(!other_salt.verify(CsrfPurpose::DeleteUser, user, &key, &token));

    let other_secret = CsrfService::new(OTHER_SECRET, "salt-1", ttl()).unwrap();
    assert!(!other_secret.verify(CsrfPurpose::DeleteUser, user, &key, &token));
}

#[test]
fn malformed_tokens_are_rejected() {
    let csrf = service();
    let (user, key) = (Uuid::new_v4(), new_key());
    let token = csrf.issue(CsrfPurpose::DeleteUser, user, &key).token;

    for bad in ["", "!!not-base64!!", &token[..token.len() - 2], &format!("{token}AA")] {
        assert!(!csrf.verify(CsrfPurpose::DeleteUser, user, &key, bad), "{bad}");
    }
}

#[test]
fn invalid_configuration_is_rejected() {
    assert!(matches!(
        CsrfService::new(SECRET, "salt", Duration::milliseconds(900).to_std().unwrap()),
        Err(CsrfConfigError::InvalidTtl)
    ));
    assert!(matches!(
        CsrfService::new(SECRET, "", ttl()),
        Err(CsrfConfigError::EmptySalt)
    ));
    assert!(matches!(
        CsrfService::new("!!not-base64!!", "salt", ttl()),
        Err(CsrfConfigError::InvalidSecret(_))
    ));
}
