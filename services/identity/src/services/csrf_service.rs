use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use chrono::{DateTime, Utc};
use ring::hmac;
use serde::Deserialize;
use shine_infra::session::SessionKey;
use std::time::Duration;
use thiserror::Error as ThisError;
use utoipa::ToSchema;
use uuid::Uuid;

/// The action a CSRF token authorizes. A token issued for one purpose is rejected for any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CsrfPurpose {
    DeleteUser,
}

impl CsrfPurpose {
    fn as_str(self) -> &'static str {
        match self {
            CsrfPurpose::DeleteUser => "delete-user",
        }
    }
}

#[derive(Debug, ThisError)]
pub enum CsrfConfigError {
    #[error("Invalid session secret: {0}")]
    InvalidSecret(String),
    #[error("The CSRF salt is empty")]
    EmptySalt,
    #[error("The CSRF token ttl is out of range")]
    InvalidTtl,
}

/// A freshly issued CSRF token.
pub struct IssuedCsrfToken {
    pub token: String,
    /// Seconds the token is valid for. It is a duration and not a timestamp, the client clock may differ.
    pub ttl: u64,
}

const EXPIRY_LEN: usize = 8;
const TAG_LEN: usize = 32;

/// Issues and verifies stateless CSRF tokens bound to a purpose and a session.
pub struct CsrfService {
    key: hmac::Key,
    /// Life time of the issued tokens in whole seconds.
    ttl: u64,
}

impl CsrfService {
    /// `session_secret` is the base64 encoded cookie secret of the session, `salt` is the secret
    /// domain separator of the derived key and `ttl` is the life time of the issued tokens.
    pub fn new(session_secret: &str, salt: &str, ttl: Duration) -> Result<Self, CsrfConfigError> {
        if salt.is_empty() {
            return Err(CsrfConfigError::EmptySalt);
        }
        let ttl = ttl.as_secs();
        if ttl == 0 || i64::try_from(ttl).is_err() {
            return Err(CsrfConfigError::InvalidTtl);
        }
        let secret = B64
            .decode(session_secret)
            .map_err(|err| CsrfConfigError::InvalidSecret(err.to_string()))?;
        let master = hmac::Key::new(hmac::HMAC_SHA256, &secret);
        let derived = hmac::sign(&master, salt.as_bytes());
        Ok(Self {
            key: hmac::Key::new(hmac::HMAC_SHA256, derived.as_ref()),
            ttl,
        })
    }

    pub fn issue(&self, purpose: CsrfPurpose, user_id: Uuid, session_key: &SessionKey) -> IssuedCsrfToken {
        self.issue_at(purpose, user_id, session_key, Utc::now())
    }

    /// Constant-time check of a token against the session of the request.
    pub fn verify(&self, purpose: CsrfPurpose, user_id: Uuid, session_key: &SessionKey, token: &str) -> bool {
        self.verify_at(purpose, user_id, session_key, token, Utc::now())
    }

    fn issue_at(
        &self,
        purpose: CsrfPurpose,
        user_id: Uuid,
        session_key: &SessionKey,
        now: DateTime<Utc>,
    ) -> IssuedCsrfToken {
        // The token is `base64url(expiry | HMAC(key, purpose | user id | session key | expiry))`, where `key` is derived
        // from the session secret and the configured salt.
        // The expiry is the unix time in seconds and the token is valid for at most `ttl` seconds from now.
        let expires_at = now
            .timestamp()
            .checked_add_unsigned(self.ttl)
            .expect("csrf expiry out of range");
        let expiry = expires_at.to_be_bytes();
        let tag = hmac::sign(&self.key, &message(purpose, user_id, session_key, &expiry));

        let mut raw = Vec::with_capacity(EXPIRY_LEN + TAG_LEN);
        raw.extend_from_slice(&expiry);
        raw.extend_from_slice(tag.as_ref());
        IssuedCsrfToken {
            token: B64.encode(raw),
            ttl: self.ttl,
        }
    }

    fn verify_at(
        &self,
        purpose: CsrfPurpose,
        user_id: Uuid,
        session_key: &SessionKey,
        token: &str,
        now: DateTime<Utc>,
    ) -> bool {
        let Ok(raw) = B64.decode(token) else {
            return false;
        };
        if raw.len() != EXPIRY_LEN + TAG_LEN {
            return false;
        }
        let (expiry, tag) = raw.split_at(EXPIRY_LEN);
        let expires_at = i64::from_be_bytes(expiry.try_into().expect("expiry length is checked"));

        // the expiry is covered by the tag, it cannot be extended without the key
        hmac::verify(&self.key, &message(purpose, user_id, session_key, expiry), tag).is_ok()
            && now.timestamp() < expires_at
    }
}

fn message(purpose: CsrfPurpose, user_id: Uuid, session_key: &SessionKey, expiry: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(64);
    msg.extend_from_slice(purpose.as_str().as_bytes());
    // the purpose is the only variable length part, the separator keeps the parts unambiguous
    msg.push(0);
    msg.extend_from_slice(user_id.as_bytes());
    msg.extend_from_slice(session_key.as_bytes());
    msg.extend_from_slice(expiry);
    msg
}

#[cfg(test)]
#[path = "./csrf_service_test.rs"]
mod csrf_service_test;
