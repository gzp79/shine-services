use super::*;
use crate::{repositories::identity::pg::PgIdentityDb, testing::TestIdentityDb};
use shine_test::test;

const TTL: Duration = Duration::from_secs(3600);
const SHORT_TTL: Duration = Duration::from_secs(60);

/// The kinds that make room for a new token by revoking the ones that expire first.
const AUTO_REVOKED: [TokenKind; 2] = [TokenKind::SingleAccess, TokenKind::Access];

fn limit() -> usize {
    MAX_TOKENS_PER_KIND as usize
}

struct Fixture {
    db: TestIdentityDb,
    service: TokenService<PgIdentityDb>,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestIdentityDb::from_env().await;
        let service = TokenService::new(db.db.clone());
        Self { db, service }
    }

    /// Creates a token and returns its hash.
    async fn create(&self, user_id: Uuid, kind: TokenKind, ttl: Duration) -> Result<String, TokenError> {
        // an access token has to be bound to a client
        let fingerprint = ClientFingerprint::from_agent("test".into()).unwrap();
        let fingerprint = (kind == TokenKind::Access).then_some(&fingerprint);
        let site_info = SiteInfo {
            agent: "test".into(),
            country: None,
            region: None,
            city: None,
        };
        let (_, info) = self
            .service
            .create_with_retry(user_id, kind, &ttl, fingerprint, None, &site_info)
            .await?;
        Ok(info.token_hash)
    }

    /// Creates `count` tokens with the same lifetime and returns their hashes, the first created first.
    async fn create_many(&self, user_id: Uuid, kind: TokenKind, count: usize, ttl: Duration) -> Vec<String> {
        let mut hashes = Vec::new();
        for _ in 0..count {
            hashes.push(self.create(user_id, kind, ttl).await.unwrap());
        }
        hashes
    }

    async fn exists(&self, token_hash: &str) -> bool {
        self.service.find_by_hash(token_hash).await.unwrap().is_some()
    }
}

#[test]
async fn creating_over_the_limit_revokes_the_token_expiring_first() {
    let fixture = Fixture::new().await;
    for kind in AUTO_REVOKED {
        let user = fixture.db.create_user().await;
        let hashes = fixture.create_many(user.id, kind, limit(), TTL).await;

        let new_hash = fixture.create(user.id, kind, TTL).await.unwrap();

        // the lifetimes are the same, so the first created is the one expiring first
        assert!(
            !fixture.exists(&hashes[0]).await,
            "{kind:?}: the first token is revoked"
        );
        for hash in &hashes[1..] {
            assert!(fixture.exists(hash).await, "{kind:?}: the others are kept");
        }
        assert!(fixture.exists(&new_hash).await);
        assert_eq!(MAX_TOKENS_PER_KIND, fixture.db.count_token_rows(user.id, kind).await);
    }
}

#[test]
async fn the_revoked_token_is_the_one_expiring_first_not_the_oldest() {
    let fixture = Fixture::new().await;
    let user = fixture.db.create_user().await;
    let kind = TokenKind::SingleAccess;

    let oldest = fixture.create(user.id, kind, TTL).await.unwrap();
    let short_lived = fixture.create(user.id, kind, SHORT_TTL).await.unwrap();
    fixture.create_many(user.id, kind, limit() - 2, TTL).await;

    fixture.create(user.id, kind, TTL).await.unwrap();

    assert!(
        !fixture.exists(&short_lived).await,
        "the token with the smallest expiry is revoked"
    );
    assert!(
        fixture.exists(&oldest).await,
        "an older token that expires later is kept"
    );
    assert_eq!(MAX_TOKENS_PER_KIND, fixture.db.count_token_rows(user.id, kind).await);
}

#[test]
async fn a_persistent_token_over_the_limit_is_rejected_and_nothing_is_revoked() {
    let fixture = Fixture::new().await;
    let user = fixture.db.create_user().await;
    let kind = TokenKind::Persistent;
    let hashes = fixture.create_many(user.id, kind, limit(), TTL).await;

    let result = fixture.create(user.id, kind, TTL).await;

    assert!(matches!(result, Err(TokenError::TooManyTokens)));
    for hash in &hashes {
        assert!(fixture.exists(hash).await);
    }
    assert_eq!(MAX_TOKENS_PER_KIND, fixture.db.count_token_rows(user.id, kind).await);
}

#[test]
async fn expired_persistent_tokens_do_not_count_against_the_limit() {
    let fixture = Fixture::new().await;
    let user = fixture.db.create_user().await;
    let kind = TokenKind::Persistent;
    let hashes = fixture.create_many(user.id, kind, limit(), TTL).await;
    fixture.db.expire_token(&hashes[0]).await;

    fixture.create(user.id, kind, TTL).await.unwrap();

    let active = fixture.service.list_by_user(&user.id).await.unwrap();
    assert_eq!(limit(), active.len());
    assert!(active.iter().all(|token| token.kind == kind && !token.is_expired));
    // an API key is never revoked silently, and the expired one is not purged either
    assert_eq!(
        MAX_TOKENS_PER_KIND + 1,
        fixture.db.count_token_rows(user.id, kind).await
    );
}

#[test]
async fn creating_removes_the_expired_tokens_of_the_same_kind_only() {
    let fixture = Fixture::new().await;
    let user = fixture.db.create_user().await;

    let single_access = fixture.create_many(user.id, TokenKind::SingleAccess, 3, TTL).await;
    let persistent = fixture.create(user.id, TokenKind::Persistent, TTL).await.unwrap();
    fixture.db.expire_token(&single_access[0]).await;
    fixture.db.expire_token(&single_access[1]).await;
    fixture.db.expire_token(&persistent).await;

    fixture.create(user.id, TokenKind::SingleAccess, TTL).await.unwrap();

    // the live one and the new one are left
    assert_eq!(2, fixture.db.count_token_rows(user.id, TokenKind::SingleAccess).await);
    assert!(fixture.exists(&single_access[2]).await);
    // the expired token of the other kind waits for a creation of its kind
    assert_eq!(1, fixture.db.count_token_rows(user.id, TokenKind::Persistent).await);
}

#[test]
async fn the_limit_is_per_user_and_per_kind() {
    let fixture = Fixture::new().await;
    let user = fixture.db.create_user().await;
    let other_user = fixture.db.create_user().await;
    let hashes = fixture
        .create_many(user.id, TokenKind::SingleAccess, limit(), TTL)
        .await;
    let other_hashes = fixture
        .create_many(other_user.id, TokenKind::SingleAccess, 3, TTL)
        .await;

    // another kind of the same user has a limit of its own
    for _ in 0..limit() {
        fixture.create(user.id, TokenKind::Persistent, TTL).await.unwrap();
    }
    // a creation of the user revokes only the tokens of the user and of the kind
    fixture.create(user.id, TokenKind::SingleAccess, TTL).await.unwrap();

    assert!(!fixture.exists(&hashes[0]).await);
    assert_eq!(
        MAX_TOKENS_PER_KIND,
        fixture.db.count_token_rows(user.id, TokenKind::Persistent).await
    );
    for hash in &other_hashes {
        assert!(fixture.exists(hash).await);
    }
}

#[test]
async fn listing_returns_the_active_tokens_newest_first() {
    let fixture = Fixture::new().await;
    let user = fixture.db.create_user().await;

    let first = fixture.create(user.id, TokenKind::SingleAccess, TTL).await.unwrap();
    let second = fixture.create(user.id, TokenKind::Persistent, TTL).await.unwrap();
    let third = fixture.create(user.id, TokenKind::SingleAccess, TTL).await.unwrap();
    fixture.db.expire_token(&second).await;

    let listed = fixture.service.list_by_user(&user.id).await.unwrap();

    let hashes: Vec<_> = listed.iter().map(|token| token.token_hash.as_str()).collect();
    assert_eq!(vec![third.as_str(), first.as_str()], hashes);
}
