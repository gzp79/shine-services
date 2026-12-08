use crate::models::{Identity, Session, SessionError};
use shine_infra::web::extracts::SiteInfo;
use std::future::Future;
use uuid::Uuid;

pub trait Sessions {
    /// Store a new session. The user is limited to a maximum number of active sessions.
    /// Older sessions are automatically removed if the limit is exceeded.
    fn store_session(
        &mut self,
        session_key_hash: String,
        fingerprint: String,
        site_info: &SiteInfo,
        identity: &Identity,
        roles: Vec<String>,
        is_linked: bool,
        max_sessions: usize,
    ) -> impl Future<Output = Result<Session, SessionError>> + Send;

    fn find_all_session_hashes_by_user(
        &mut self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Vec<String>, SessionError>> + Send;

    fn find_all_sessions_by_user(
        &mut self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Vec<Session>, SessionError>> + Send;

    fn find_session_by_hash(
        &mut self,
        user_id: Uuid,
        session_key_hash: &str,
    ) -> impl Future<Output = Result<Option<Session>, SessionError>> + Send;

    fn update_session_user_by_hash(
        &mut self,
        session_key_hash: &str,
        identity: &Identity,
        roles: &[String],
        is_linked: bool,
    ) -> impl Future<Output = Result<Option<Session>, SessionError>> + Send;

    /// Rewrite the user data of an open session and start its lifetime again. A session that is expired or
    /// missing is not touched and `None` is returned.
    fn refresh_session_by_hash(
        &mut self,
        session_key_hash: &str,
        identity: &Identity,
        roles: &[String],
        is_linked: bool,
    ) -> impl Future<Output = Result<Option<Session>, SessionError>> + Send;

    fn delete_session_by_hash(
        &mut self,
        user_id: Uuid,
        session_key_hash: &str,
    ) -> impl Future<Output = Result<(), SessionError>> + Send;

    fn delete_all_sessions_by_user(&mut self, user_id: Uuid) -> impl Future<Output = Result<(), SessionError>> + Send;
}
