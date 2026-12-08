use crate::models::IdentityError;
use thiserror::Error as ThisError;

#[derive(Debug, ThisError)]
pub enum TokenError {
    #[error("Retry limit reached for token creation")]
    RetryLimitReached,
    #[error("Too many active tokens")]
    TooManyTokens,
    #[error(transparent)]
    IdentityError(#[from] IdentityError),
}
