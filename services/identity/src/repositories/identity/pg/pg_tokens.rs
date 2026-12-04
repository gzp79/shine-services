use crate::{
    models::{Identity, IdentityError, IdentityKind, TokenInfo, TokenKind},
    repositories::identity::{
        pg::{PgIdentityBuildError, PgIdentityDbContext},
        Tokens,
    },
};
use bytes::BytesMut;
use chrono::{DateTime, Duration, Utc};
use postgres_from_row::FromRow;
use shine_infra::{
    db::postgres::{PgClient, PgConvertError, PgError, PgErrorChecks, PgValueTypeInt2, ToPgType},
    email::{Email, NORM_EMAIL_VERSION},
    pg_query,
    web::extracts::{ClientFingerprint, SiteInfo},
};
use tokio_postgres::types::{accepts, to_sql_checked, FromSql, IsNull, ToSql, Type as PGType};
use tracing::instrument;
use uuid::Uuid;

impl ToSql for TokenKind {
    fn to_sql(&self, ty: &PGType, out: &mut BytesMut) -> Result<IsNull, PgConvertError> {
        let value: i16 = match self {
            TokenKind::SingleAccess => 1,
            TokenKind::Persistent => 2,
            TokenKind::Access => 3,
            TokenKind::EmailAccess => 4,
        };
        value.to_sql(ty, out)
    }

    accepts!(INT2);
    to_sql_checked!();
}

impl FromSql<'_> for TokenKind {
    fn from_sql(ty: &PGType, raw: &[u8]) -> Result<TokenKind, PgConvertError> {
        let value = i16::from_sql(ty, raw)?;
        match value {
            1 => Ok(TokenKind::SingleAccess),
            2 => Ok(TokenKind::Persistent),
            3 => Ok(TokenKind::Access),
            4 => Ok(TokenKind::EmailAccess),
            _ => Err(PgConvertError::from("Invalid value for TokenKind")),
        }
    }

    accepts!(INT2);
}

impl ToPgType for TokenKind {
    type PgValueType = PgValueTypeInt2;
}

#[derive(FromRow)]
struct InsertTokenRow {
    created: DateTime<Utc>,
    expire: DateTime<Utc>,
}

pg_query!( InsertToken =>
    in = user_id: Uuid, token: &str,
        kind: TokenKind, fingerprint: Option<&str>, encrypted_email: Option<&str>,
        expire_s: i32,
        agent: &str, country: Option<&str>, region: Option<&str>, city: Option<&str>;
    out = InsertTokenRow;
    sql =  r#"
        INSERT INTO login_tokens (
                user_id, token, created,
                kind, fingerprint, encrypted_email,
                expire,
                agent, country, region, city)
            VALUES (
                $1, $2, now(),
                $3, $4, $5,
                now() + $6 * interval '1 seconds',
                $7, $8, $9, $10)
        RETURNING created, expire
    "#
);

#[derive(FromRow)]
struct TokenRow {
    user_id: Uuid,
    token: String,
    created: DateTime<Utc>,
    expire: DateTime<Utc>,
    fingerprint: Option<String>,
    encrypted_email: Option<String>,
    kind: TokenKind,
    is_expired: bool,
    agent: String,
    country: Option<String>,
    region: Option<String>,
    city: Option<String>,
}

pg_query!( FindByHashToken =>
    in = token: &str;
    out = TokenRow;
    sql = r#"
        SELECT t.user_id, t.token, t.created, t.expire, t.fingerprint, t.encrypted_email, t.kind, t.expire < now() is_expired,
                t.agent, t.country, t.region, t.city
            FROM login_tokens t
            WHERE t.token = $1
    "#
);

pg_query!( ListByUser =>
    in = user_id: Uuid;
    out = TokenRow;
    sql = r#"
        SELECT t.user_id, t.token, t.created, t.expire, t.fingerprint, t.encrypted_email, t.kind, t.expire < now() is_expired,
                t.agent, t.country, t.region, t.city
            FROM login_tokens t
            WHERE t.user_id = $1 AND t.expire > now()
            ORDER BY t.created DESC
    "#
);

pg_query!( TrimByUser =>
    in = user_id: Uuid, kind: TokenKind, keep: i64;
    sql = r#"
        DELETE FROM login_tokens
            WHERE user_id = $1 AND kind = $2
                AND (expire <= now()
                    OR token IN (
                        SELECT token FROM login_tokens WHERE user_id = $1 AND kind = $2
                            ORDER BY expire DESC OFFSET $3
                    ))
    "#
);

pg_query!( CountActiveByKind =>
    in = user_id: Uuid, kind: TokenKind;
    out = count: i64;
    sql = r#"
        SELECT count(*) AS count FROM login_tokens
            WHERE user_id = $1 AND kind = $2 AND expire > now()
    "#
);

pg_query!( DeleteToken =>
    in = token: &str, kind: TokenKind;
    sql = r#"
        DELETE FROM login_tokens WHERE token = $1 AND kind = $2
    "#
);

pg_query!( DeleteByUser =>
    in = user_id: Uuid, token: &str;
    sql = r#"
        DELETE FROM login_tokens WHERE user_id = $1 AND token = $2
    "#
);

pg_query!( DeleteAllByUser =>
    in = user_id: Uuid, kind: TokenKind;
    sql = r#"
        DELETE FROM login_tokens 
        WHERE user_id = $1 AND kind = $2
    "#
);

#[derive(FromRow)]
struct IdentityTokenRow {
    user_id: Uuid,
    kind: IdentityKind,
    name: String,
    encrypted_email: Option<String>,
    encrypted_normalized_email: Option<String>,
    email_confirmed: bool,
    created: DateTime<Utc>,
    token_hash: String,
    token_created: DateTime<Utc>,
    token_expire: DateTime<Utc>,
    token_fingerprint: Option<String>,
    token_encrypted_email: Option<String>,
    token_kind: TokenKind,
    token_is_expired: bool,
    token_agent: String,
    token_country: Option<String>,
    token_region: Option<String>,
    token_city: Option<String>,
}

// Test token for use. Compared to find it also returns the identity
pg_query!( TestToken =>
    in = token: &str, allowed_kind: &[TokenKind];
    out = IdentityTokenRow;
    sql = r#"
        SELECT i.user_id, i.kind, i.name, i.encrypted_email, i.encrypted_normalized_email, i.email_confirmed, i.created,
                t.token token_hash,
                t.created token_created,
                t.expire token_expire,
                t.fingerprint token_fingerprint,
                t.encrypted_email token_encrypted_email,
                t.kind token_kind,
                t.expire < now() token_is_expired,
                t.agent token_agent,
                t.country token_country,
                t.region token_region,
                t.city token_city
            FROM login_tokens t, identities i
            WHERE t.user_id = i.user_id
                AND t.token = $1
                AND t.kind = any($2)
    "#
);

// Test token for use. Compared to find it also returns the identity
pg_query!( TakeToken =>
    in = token: &str, allowed_kind: &[TokenKind];
    out = IdentityTokenRow;
    sql = r#"
    WITH t AS (
        DELETE FROM login_tokens lt
        WHERE lt.token = $1 AND lt.kind = any($2)
        RETURNING *        
    )
    SELECT i.user_id, i.kind, i.name, i.encrypted_email, i.encrypted_normalized_email, i.email_confirmed, i.created,
        t.token token_hash,
        t.created token_created,
        t.expire token_expire,
        t.fingerprint token_fingerprint,
        t.encrypted_email token_encrypted_email,
        t.kind token_kind,
        t.expire < now() token_is_expired,
        t.agent token_agent,
        t.country token_country,
        t.region token_region,
        t.city token_city
    FROM t, identities i
    WHERE t.user_id = i.user_id
    "#
);

#[derive(Clone)]
pub struct PgTokensStatements {
    insert: InsertToken,
    find_by_hash: FindByHashToken,
    list_by_user: ListByUser,
    trim_by_user: TrimByUser,
    count_active_by_kind: CountActiveByKind,
    delete: DeleteToken,
    delete_by_user: DeleteByUser,
    delete_all_by_user: DeleteAllByUser,
    test: TestToken,
    take: TakeToken,
}

impl PgTokensStatements {
    pub async fn new(client: &PgClient) -> Result<Self, PgIdentityBuildError> {
        Ok(Self {
            insert: InsertToken::new(client).await.map_err(PgError::from)?,
            find_by_hash: FindByHashToken::new(client).await.map_err(PgError::from)?,
            list_by_user: ListByUser::new(client).await.map_err(PgError::from)?,
            trim_by_user: TrimByUser::new(client).await.map_err(PgError::from)?,
            count_active_by_kind: CountActiveByKind::new(client).await.map_err(PgError::from)?,
            delete: DeleteToken::new(client).await.map_err(PgError::from)?,
            delete_by_user: DeleteByUser::new(client).await.map_err(PgError::from)?,
            delete_all_by_user: DeleteAllByUser::new(client).await.map_err(PgError::from)?,
            test: TestToken::new(client).await.map_err(PgError::from)?,
            take: TakeToken::new(client).await.map_err(PgError::from)?,
        })
    }
}

impl Tokens for PgIdentityDbContext<'_> {
    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn store_token(
        &mut self,
        user_id: Uuid,
        kind: TokenKind,
        token_hash: &str,
        time_to_live: &Duration,
        fingerprint_to_bind_to: Option<&ClientFingerprint>,
        email_to_bind_to: Option<&str>,
        site_info: &SiteInfo,
    ) -> Result<TokenInfo, IdentityError> {
        let time_to_live = time_to_live.num_seconds() as i32;
        assert!(time_to_live > 2);

        let encrypted_email = email_to_bind_to
            .map(|email| self.email_protection.encrypt(email))
            .transpose()?;

        let row = match self
            .stmts_tokens
            .insert
            .query_one(
                &self.client,
                user_id,
                token_hash,
                kind,
                fingerprint_to_bind_to.map(|f| f.as_str()),
                encrypted_email.as_deref(),
                time_to_live,
                site_info.agent.as_str(),
                site_info.country.as_deref(),
                site_info.region.as_deref(),
                site_info.city.as_deref(),
            )
            .await
        {
            Ok(row) => row,
            Err(err) if err.is_constraint("login_tokens", "idx_token") => {
                return Err(IdentityError::TokenConflict);
            }
            Err(err) if err.is_constraint("login_tokens", "idx_one_email_token_per_user") => {
                return Err(IdentityError::TokenConflict);
            }
            Err(err) if err.is_constraint("login_tokens", "chk_required_fingerprint") => {
                return Err(IdentityError::TokenMissingFingerprint);
            }
            Err(err) if err.is_constraint("login_tokens", "chk_required_email") => {
                return Err(IdentityError::TokenMissingEmail);
            }
            Err(err) => {
                return Err(PgError::from(err).into());
            }
        };

        Ok(TokenInfo {
            user_id,
            kind,
            token_hash: token_hash.to_owned(),
            created_at: row.created,
            expire_at: row.expire,
            is_expired: false,
            bound_fingerprint: fingerprint_to_bind_to.map(|f| f.to_string()),
            bound_email: email_to_bind_to.and_then(|e| Email::new(e).ok()),
            agent: site_info.agent.clone(),
            country: site_info.country.clone(),
            region: site_info.region.clone(),
            city: site_info.city.clone(),
        })
    }

    #[instrument(level = "info", skip_all)]
    async fn find_by_hash(&mut self, token_hash: &str) -> Result<Option<TokenInfo>, IdentityError> {
        self.stmts_tokens
            .find_by_hash
            .query_opt(&self.client, token_hash)
            .await
            .map_err(PgError::from)?
            .map(|row| {
                let email = row
                    .encrypted_email
                    .as_deref()
                    .map(|email| {
                        let decrypted = self.email_protection.decrypt(email)?;
                        Email::new(decrypted).map_err(|_| {
                            IdentityError::DataProtectionError(
                                shine_infra::crypto::DataProtectionError::DecryptionError,
                            )
                        })
                    })
                    .transpose()?;

                Ok(TokenInfo {
                    user_id: row.user_id,
                    kind: row.kind,
                    token_hash: row.token,
                    created_at: row.created,
                    expire_at: row.expire,
                    is_expired: row.is_expired,
                    bound_fingerprint: row.fingerprint,
                    bound_email: email,
                    agent: row.agent,
                    country: row.country,
                    region: row.region,
                    city: row.city,
                })
            })
            .transpose()
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn find_by_user(&mut self, user_id: &Uuid) -> Result<Vec<TokenInfo>, IdentityError> {
        self.stmts_tokens
            .list_by_user
            .query(&self.client, *user_id)
            .await
            .map_err(PgError::from)?
            .into_iter()
            .map(|row| {
                let email = row
                    .encrypted_email
                    .as_deref()
                    .map(|email| {
                        let decrypted = self.email_protection.decrypt(email)?;
                        Email::new(decrypted).map_err(|_| {
                            IdentityError::DataProtectionError(
                                shine_infra::crypto::DataProtectionError::DecryptionError,
                            )
                        })
                    })
                    .transpose()?;

                Ok(TokenInfo {
                    user_id: row.user_id,
                    kind: row.kind,
                    token_hash: row.token,
                    created_at: row.created,
                    expire_at: row.expire,
                    is_expired: row.is_expired,
                    bound_fingerprint: row.fingerprint,
                    bound_email: email,
                    agent: row.agent,
                    country: row.country,
                    region: row.region,
                    city: row.city,
                })
            })
            .collect::<Result<_, _>>()
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn trim_tokens_by_user(&mut self, user_id: Uuid, kind: TokenKind, keep: i64) -> Result<u64, IdentityError> {
        let count = self
            .stmts_tokens
            .trim_by_user
            .execute(&self.client, user_id, kind, keep)
            .await
            .map_err(PgError::from)?;
        Ok(count)
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn count_active_by_kind(&mut self, user_id: Uuid, kind: TokenKind) -> Result<i64, IdentityError> {
        let count = self
            .stmts_tokens
            .count_active_by_kind
            .query_one(&self.client, user_id, kind)
            .await
            .map_err(PgError::from)?;
        Ok(count)
    }

    #[instrument(level = "info", skip_all)]
    async fn delete_token_by_hash(&mut self, kind: TokenKind, token_hash: &str) -> Result<Option<()>, IdentityError> {
        let count = self
            .stmts_tokens
            .delete
            .execute(&self.client, token_hash, kind)
            .await
            .map_err(PgError::from)?;
        if count == 1 {
            Ok(Some(()))
        } else {
            Ok(None)
        }
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn delete_token_by_user(&mut self, user_id: Uuid, token_hash: &str) -> Result<Option<()>, IdentityError> {
        let count = self
            .stmts_tokens
            .delete_by_user
            .execute(&self.client, user_id, token_hash)
            .await
            .map_err(PgError::from)?;
        if count == 1 {
            Ok(Some(()))
        } else {
            Ok(None)
        }
    }

    #[instrument(level = "info", skip_all, fields(user_id = %user_id))]
    async fn delete_all_token_by_user(&mut self, user_id: Uuid, kinds: &[TokenKind]) -> Result<(), IdentityError> {
        for kind in kinds {
            self.stmts_tokens
                .delete_all_by_user
                .execute(&self.client, user_id, *kind)
                .await
                .map_err(PgError::from)?;
        }
        Ok(())
    }

    /// Test the presence of a token and return the identity if found.
    #[instrument(level = "info", skip_all)]
    async fn test_token(
        &mut self,
        allowed_kind: &[TokenKind],
        token_hash: &str,
    ) -> Result<Option<(Identity, TokenInfo)>, IdentityError> {
        let row = self
            .stmts_tokens
            .test
            .query_opt(&self.client, token_hash, allowed_kind)
            .await
            .map_err(PgError::from)?;
        row.map(|row| {
            let bound_email = row
                .token_encrypted_email
                .as_deref()
                .map(|email| {
                    let decrypted = self.email_protection.decrypt(email)?;
                    Email::new(decrypted).map_err(|_| {
                        IdentityError::DataProtectionError(shine_infra::crypto::DataProtectionError::DecryptionError)
                    })
                })
                .transpose()?;
            let token = TokenInfo {
                user_id: row.user_id,
                kind: row.token_kind,
                token_hash: row.token_hash,
                created_at: row.token_created,
                expire_at: row.token_expire,
                is_expired: row.token_is_expired,
                bound_fingerprint: row.token_fingerprint,
                bound_email,
                agent: row.token_agent,
                country: row.token_country,
                region: row.token_region,
                city: row.token_city,
            };

            let identity_email = match (row.encrypted_email, row.encrypted_normalized_email) {
                (Some(enc_raw), Some(enc_norm)) => {
                    let raw = self.email_protection.decrypt(&enc_raw)?;
                    let normalized = self.email_protection.decrypt_versioned(NORM_EMAIL_VERSION, &enc_norm)?;
                    Some(Email::from_parts(raw, normalized))
                }
                _ => None,
            };
            let identity = Identity {
                id: row.user_id,
                kind: row.kind,
                name: row.name,
                email: identity_email,
                is_email_confirmed: row.email_confirmed,
                created: row.created,
            };

            Ok((identity, token))
        })
        .transpose()
    }

    /// Take a token and return the identity if found.
    /// The token is deleted from the database.
    #[instrument(level = "info", skip_all)]
    async fn take_token(
        &mut self,
        allowed_kind: &[TokenKind],
        token_hash: &str,
    ) -> Result<Option<(Identity, TokenInfo)>, IdentityError> {
        let row = self
            .stmts_tokens
            .take
            .query_opt(&self.client, token_hash, allowed_kind)
            .await
            .map_err(PgError::from)?;
        row.map(|row| {
            let bound_email = row
                .token_encrypted_email
                .as_deref()
                .map(|email| {
                    let decrypted = self.email_protection.decrypt(email)?;
                    Email::new(decrypted).map_err(|_| {
                        IdentityError::DataProtectionError(shine_infra::crypto::DataProtectionError::DecryptionError)
                    })
                })
                .transpose()?;
            let token = TokenInfo {
                user_id: row.user_id,
                kind: row.token_kind,
                token_hash: row.token_hash,
                created_at: row.token_created,
                expire_at: row.token_expire,
                is_expired: row.token_is_expired,
                bound_fingerprint: row.token_fingerprint,
                bound_email,
                agent: row.token_agent,
                country: row.token_country,
                region: row.token_region,
                city: row.token_city,
            };

            let identity_email = match (row.encrypted_email, row.encrypted_normalized_email) {
                (Some(enc_raw), Some(enc_norm)) => {
                    let raw = self.email_protection.decrypt(&enc_raw)?;
                    let normalized = self.email_protection.decrypt_versioned(NORM_EMAIL_VERSION, &enc_norm)?;
                    Some(Email::from_parts(raw, normalized))
                }
                _ => None,
            };
            let identity = Identity {
                id: row.user_id,
                kind: row.kind,
                name: row.name,
                email: identity_email,
                is_email_confirmed: row.email_confirmed,
                created: row.created,
            };

            Ok((identity, token))
        })
        .transpose()
    }
}
