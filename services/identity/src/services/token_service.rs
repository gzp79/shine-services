use crate::{
    models::{Identity, IdentityError, TokenError, TokenInfo, TokenKind},
    repositories::identity::{IdentityDb, Tokens},
};
use ring::digest;
use shine_infra::{
    telemetry::secret_tag,
    web::extracts::{ClientFingerprint, SiteInfo},
};
use std::time::Duration;
use uuid::Uuid;

/// Most tokens of one kind a user can hold.
const MAX_TOKENS_PER_KIND: i64 = 20;

pub struct TokenService<DB: IdentityDb> {
    db: DB,
}

impl<DB: IdentityDb> TokenService<DB> {
    pub fn new(db: DB) -> Self {
        Self { db }
    }

    #[tracing::instrument(level = "debug", skip_all, fields(token_fp = secret_tag(token_hash)))]
    pub async fn find_by_hash(&self, token_hash: &str) -> Result<Option<TokenInfo>, IdentityError> {
        let mut ctx = self.db.create_context().await?;
        ctx.find_by_hash(token_hash).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn list_by_user(&self, user_id: &Uuid) -> Result<Vec<TokenInfo>, IdentityError> {
        let mut ctx = self.db.create_context().await?;
        ctx.find_by_user(user_id).await
    }

    #[tracing::instrument(level = "debug", skip_all, fields(token_fp = tracing::field::Empty))]
    pub async fn test(
        &self,
        allowed_kinds: &[TokenKind],
        token: &str,
    ) -> Result<Option<(Identity, TokenInfo)>, IdentityError> {
        let mut ctx = self.db.create_context().await?;
        let token_hash = traced_hash_token(token);
        ctx.test_token(allowed_kinds, &token_hash).await
    }

    #[tracing::instrument(level = "debug", skip_all, fields(token_fp = tracing::field::Empty))]
    pub async fn take(
        &self,
        allowed_kinds: &[TokenKind],
        token: &str,
    ) -> Result<Option<(Identity, TokenInfo)>, IdentityError> {
        let mut ctx = self.db.create_context().await?;
        let token_hash = traced_hash_token(token);
        ctx.take_token(allowed_kinds, &token_hash).await
    }

    #[tracing::instrument(level = "debug", skip_all, fields(token_fp = tracing::field::Empty))]
    pub async fn delete(&self, kind: TokenKind, token: &str) -> Result<Option<()>, IdentityError> {
        let mut ctx = self.db.create_context().await?;
        let token_hash = traced_hash_token(token);
        ctx.delete_token_by_hash(kind, &token_hash).await
    }

    #[tracing::instrument(level = "debug", skip_all, fields(user_id = %user_id, token_fp = secret_tag(token_hash)))]
    pub async fn delete_by_user(&self, user_id: Uuid, token_hash: &str) -> Result<Option<()>, IdentityError> {
        let mut ctx = self.db.create_context().await?;
        ctx.delete_token_by_user(user_id, token_hash).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn delete_all_by_user(&self, user_id: Uuid, kinds: &[TokenKind]) -> Result<(), IdentityError> {
        let mut ctx = self.db.create_context().await?;
        ctx.delete_all_token_by_user(user_id, kinds).await
    }

    #[tracing::instrument(level = "debug", skip_all, fields(user_id = %user_id, token_fp = tracing::field::Empty))]
    pub async fn create_with_retry(
        &self,
        user_id: Uuid,
        kind: TokenKind,
        ttl: &Duration,
        fingerprint: Option<&ClientFingerprint>,
        email: Option<&str>,
        site_info: &SiteInfo,
    ) -> Result<(String, TokenInfo), TokenError> {
        const MAX_RETRY_COUNT: usize = 10;

        let ttl = &chrono::Duration::from_std(*ttl).expect("token ttl is validated to fit");

        {
            let mut ctx = self.db.create_context().await?;
            if kind.is_auto_revoked() {
                ctx.trim_tokens_by_user(user_id, kind, MAX_TOKENS_PER_KIND - 1).await?;
            } else {
                // The active ones are never revoked silently. A parallel burst can overshoot the limit slightly.
                if ctx.count_active_by_kind(user_id, kind).await? >= MAX_TOKENS_PER_KIND {
                    return Err(TokenError::TooManyTokens);
                }
            }
        }

        let mut retry_count = 0;
        loop {
            tracing::debug!("Creating new token; retry: {retry_count:#?}");
            if retry_count > MAX_RETRY_COUNT {
                return Err(TokenError::RetryLimitReached);
            }
            retry_count += 1;

            let token = Uuid::new_v4().to_string();
            let token_hash = traced_hash_token(&token);

            // Business rule: If token kind must be unique per user, delete old tokens first
            if kind.is_unique() {
                self.delete_all_by_user(user_id, &[kind]).await?;
            }

            let mut ctx = self.db.create_context().await?;
            match ctx
                .store_token(user_id, kind, &token_hash, ttl, fingerprint, email, site_info)
                .await
            {
                Ok(token_info) => return Ok((token, token_info)),
                Err(IdentityError::TokenConflict) => continue,
                Err(err) => return Err(TokenError::IdentityError(err)),
            }
        }
    }
}

/// Generate a (crypto) hashed version of a token to protect data at rest.
fn traced_hash_token(token: &str) -> String {
    let hash = hex::encode(digest::digest(&digest::SHA256, token.as_bytes()));
    tracing::Span::current().record("token_fp", secret_tag(&hash));
    hash
}

#[cfg(test)]
#[path = "token_service_test.rs"]
mod token_service_test;
