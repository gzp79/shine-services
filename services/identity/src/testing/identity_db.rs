use crate::{
    models::{Identity, TokenKind},
    repositories::{
        identity::{pg::PgIdentityDb, Identities, IdentityDb},
        migrate_postgres, EmailProtectionConfig,
    },
};
use shine_infra_testing::db::postgres::TestPg;
use uuid::Uuid;

/// The identity repository on the test Postgres.
pub struct TestIdentityDb {
    pub pg: TestPg,
    pub db: PgIdentityDb,
}

impl TestIdentityDb {
    pub async fn from_env() -> Self {
        let pg = TestPg::from_env().await;
        migrate_postgres(&pg.pool).await.unwrap();
        // 32 zero bytes, the length the encryption key needs
        let config = EmailProtectionConfig {
            encryption_key: "A".repeat(43),
            hash_key: "A".repeat(43),
        };
        let db = PgIdentityDb::new(&pg.pool, &config).await.unwrap();
        Self { pg, db }
    }

    /// Creates a user without an email.
    pub async fn create_user(&self) -> Identity {
        let id = Uuid::new_v4();
        let name = format!("t{}", &id.simple().to_string()[..12]);
        let mut ctx = self.db.create_context().await.unwrap();
        ctx.create_user(id, &name, None).await.unwrap()
    }

    /// How many token rows the user has of the kind, the expired ones included.
    pub async fn count_token_rows(&self, user_id: Uuid, kind: TokenKind) -> i64 {
        let client = self.pg.direct_pool.get().await.unwrap();
        let sql = format!(
            "SELECT count(*) FROM login_tokens WHERE user_id = '{user_id}' AND kind = {}",
            kind_value(kind)
        );
        client.query_one(sql.as_str(), &[]).await.unwrap().get(0)
    }

    /// Moves the expiry of a token into the past, as the time would.
    pub async fn expire_token(&self, token_hash: &str) {
        let client = self.pg.direct_pool.get().await.unwrap();
        let sql = format!("UPDATE login_tokens SET expire = now() - interval '1 minute' WHERE token = '{token_hash}'");
        client.batch_execute(sql.as_str()).await.unwrap();
    }
}

/// The value of the kind in the `login_tokens.kind` column.
fn kind_value(kind: TokenKind) -> i16 {
    match kind {
        TokenKind::SingleAccess => 1,
        TokenKind::Persistent => 2,
        TokenKind::Access => 3,
        TokenKind::EmailAccess => 4,
    }
}
