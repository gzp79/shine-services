use crate::models::{CreateUserError, EmailSenderError, IdentityError, TokenError};
use shine_infra::web::responses::Problem;
use thiserror::Error as ThisError;

const TOKEN_EXPIRED: &str = "email-token-expired";
const INVALID_TOKEN: &str = "email-invalid-token";
const MISSING_EMAIL: &str = "email-missing-email";
const EMAIL_CONFLICT: &str = "email-conflict";

#[derive(Debug, ThisError)]
pub enum EmailAuthError {
    #[error("Invalid token")]
    InvalidToken,
    #[error("Token expired")]
    TokenExpired,
    #[error("User in token is not matching")]
    TokenWrongUser,
    #[error("No email to validate")]
    MissingEmail,
    #[error("Email already in use")]
    EmailConflict,
    #[error(transparent)]
    IdentityError(#[from] IdentityError),
    #[error(transparent)]
    CreateUserError(#[from] CreateUserError),
    #[error(transparent)]
    TokenError(#[from] TokenError),
    #[error(transparent)]
    EmailSenderError(#[from] EmailSenderError),
}

impl From<EmailAuthError> for Problem {
    fn from(err: EmailAuthError) -> Self {
        match err {
            EmailAuthError::InvalidToken => Problem::bad_request(INVALID_TOKEN),
            EmailAuthError::TokenExpired => Problem::bad_request(TOKEN_EXPIRED).with_sensitive("tokenExpired"),
            EmailAuthError::TokenWrongUser => Problem::bad_request(TOKEN_EXPIRED).with_sensitive("wrongUser"),
            EmailAuthError::MissingEmail => Problem::precondition_failed(MISSING_EMAIL),
            EmailAuthError::EmailConflict => Problem::precondition_failed(EMAIL_CONFLICT),
            EmailAuthError::IdentityError(IdentityError::UserDeleted) => {
                Problem::unauthorized_ty(TOKEN_EXPIRED).with_sensitive("userDeleted")
            }
            EmailAuthError::CreateUserError(CreateUserError::IdentityError(err)) => Problem::from(err),
            EmailAuthError::IdentityError(error) => Problem::internal_error().with_sensitive(Problem::from(error)),
            EmailAuthError::CreateUserError(error) => Problem::internal_error()
                .with_detail(error.to_string())
                .with_sensitive_dbg(error),
            EmailAuthError::TokenError(TokenError::IdentityError(err)) => Problem::from(err),
            EmailAuthError::TokenError(error) => Problem::internal_error().with_sensitive(format!("{error}")),
            EmailAuthError::EmailSenderError(error) => Problem::internal_error().with_sensitive(Problem::from(error)),
        }
    }
}
