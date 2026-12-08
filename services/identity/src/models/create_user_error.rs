use crate::models::IdentityError;
use shine_infra::web::responses::Problem;
use thiserror::Error as ThisError;

#[derive(Debug, ThisError)]
pub enum CreateUserError {
    #[error("Retry limit reached for user creation")]
    RetryLimitReached,
    #[error(transparent)]
    IdentityError(#[from] IdentityError),
}

impl From<CreateUserError> for Problem {
    fn from(err: CreateUserError) -> Self {
        match err {
            CreateUserError::IdentityError(err) => err.into(),
            CreateUserError::RetryLimitReached => Problem::internal_error()
                .with_detail(err.to_string())
                .with_sensitive_dbg(err),
        }
    }
}
