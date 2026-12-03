use crate::models::{AuthError, AuthSession, Identity};

/// Result of a successful authentication attempt
pub struct AuthenticationSuccess {
    pub identity: Identity,
    pub create_access_token: bool,
    pub auth_session: AuthSession,
    pub rotated_token: Option<String>,
}

/// Result of a failed authentication attempt
pub struct AuthenticationFailure {
    pub error: AuthError,
    pub auth_session: AuthSession,
}
