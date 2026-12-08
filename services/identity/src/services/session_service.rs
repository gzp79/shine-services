use crate::{
    models::{Identity, Session, SessionError},
    repositories::session::{SessionDb, Sessions},
};
use ring::rand::SystemRandom;
use shine_infra::{
    session::SessionKey,
    telemetry::secret_tag,
    web::extracts::{ClientFingerprint, SiteInfo},
};
use uuid::Uuid;

/// The most sessions a user holds. Creating one over it silently removes the sessions that expire first.
const MAX_SESSIONS_PER_USER: usize = 20;

pub struct SessionService<DB: SessionDb> {
    db: DB,
    random: SystemRandom,
}

impl<DB> SessionService<DB>
where
    DB: SessionDb,
{
    pub fn new(db: DB) -> Self {
        Self {
            db,
            random: SystemRandom::new(),
        }
    }

    /// Creates a new session for the given user. This is the only place where the generated raw session key is accessible in the server,
    /// all the other raw keys are provided by the client and are not stored.
    #[tracing::instrument(level = "debug", skip_all, fields(session_fp = tracing::field::Empty))]
    pub async fn create(
        &self,
        identity: &Identity,
        roles: Vec<String>,
        is_linked: bool,
        fingerprint: &ClientFingerprint,
        site_info: &SiteInfo,
    ) -> Result<(Session, SessionKey), SessionError> {
        let fingerprint = fingerprint.to_string();
        let session_key = SessionKey::new_random(&self.random)?;
        let session_key_hash = traced_hash_key(&session_key);

        let mut db = self.db.create_context().await?;
        let session = db
            .store_session(
                session_key_hash,
                fingerprint,
                site_info,
                identity,
                roles,
                is_linked,
                MAX_SESSIONS_PER_USER,
            )
            .await?;
        Ok((session, session_key))
    }

    #[cfg(test)]
    /// Update the user information of a single session.
    #[tracing::instrument(level = "debug", skip_all, fields(session_fp = tracing::field::Empty))]
    pub async fn update_user_info(
        &self,
        session_key: &SessionKey,
        identity: &Identity,
        roles: &[String],
        is_linked: bool,
    ) -> Result<Option<Session>, SessionError> {
        let session_key_hash = traced_hash_key(session_key);
        let mut db = self.db.create_context().await?;
        db.update_session_user_by_hash(&session_key_hash, identity, roles, is_linked)
            .await
    }

    /// Rewrite the user information of a single session and start its lifetime again. It is the only way to
    /// keep a session alive; `None` if the session is expired or removed.
    #[tracing::instrument(level = "debug", skip_all, fields(user_id = %identity.id, session_fp = tracing::field::Empty))]
    pub async fn refresh(
        &self,
        session_key: &SessionKey,
        identity: &Identity,
        roles: &[String],
        is_linked: bool,
    ) -> Result<Option<Session>, SessionError> {
        let session_key_hash = traced_hash_key(session_key);
        let mut db = self.db.create_context().await?;
        db.refresh_session_by_hash(&session_key_hash, identity, roles, is_linked)
            .await
    }

    /// Update the user information in all the session of a user
    /// This is not an atomic operation, if new sessions are created they are not touched, but they should
    /// have the new value already.
    #[tracing::instrument(level = "debug", skip_all, fields(user_id = %identity.id))]
    pub async fn update_all(&self, identity: &Identity, roles: &[String], is_linked: bool) -> Result<(), SessionError> {
        let mut db = self.db.create_context().await?;

        let key_hashes = db.find_all_session_hashes_by_user(identity.id).await?;
        for key_hash in key_hashes {
            tracing::debug!("Updating session user info for: {}", secret_tag(&key_hash));
            db.update_session_user_by_hash(&key_hash, identity, roles, is_linked)
                .await?;
        }

        Ok(())
    }

    /// Get all the active session of the given user.
    #[tracing::instrument(level = "debug", skip_all, fields(user_id = %user_id))]
    pub async fn find_all(&self, user_id: Uuid) -> Result<Vec<Session>, SessionError> {
        let mut db = self.db.create_context().await?;
        db.find_all_sessions_by_user(user_id).await
    }

    #[tracing::instrument(level = "debug", skip_all, fields(user_id = %user_id, session_fp = tracing::field::Empty))]
    pub async fn find(&self, user_id: Uuid, session_key: &SessionKey) -> Result<Option<Session>, SessionError> {
        let session_key_hash = traced_hash_key(session_key);
        let mut db = self.db.create_context().await?;
        db.find_session_by_hash(user_id, &session_key_hash).await
    }

    /// Remove an active session of the given user.
    #[tracing::instrument(level = "debug", skip_all, fields(user_id = %user_id, session_fp = tracing::field::Empty))]
    pub async fn remove(&self, user_id: Uuid, session_key: &SessionKey) -> Result<(), SessionError> {
        let session_key_hash = traced_hash_key(session_key);
        let mut db = self.db.create_context().await?;
        db.delete_session_by_hash(user_id, &session_key_hash).await
    }

    /// Remove all the active session of the given user.
    #[tracing::instrument(level = "debug", skip_all, fields(user_id = %user_id))]
    pub async fn remove_all(&self, user_id: Uuid) -> Result<(), SessionError> {
        let mut db = self.db.create_context().await?;
        db.delete_all_sessions_by_user(user_id).await
    }
}

/// Generate a (crypto) hashed version of a session key to protect data in rest.
fn traced_hash_key(key: &SessionKey) -> String {
    // there is no need for a complex hash as key has a big entropy already
    // and it'd be too expensive to invert the hashing.
    let hash = key.key_hash();
    tracing::Span::current().record("session_fp", secret_tag(&hash));
    hash
}

#[cfg(test)]
#[path = "./session_service_test.rs"]
mod session_service_test;
