mod auth_mail_handler;
mod auth_page_renderer;
mod authentication_handler;
mod credential_handler;
mod delete_user_handler;
mod email_token_handler;
mod external_login_handler;
mod guest_login_handler;
mod identity_search_handler;
mod logout_handler;
mod permission_handler;
mod user_session_handler;

pub use self::{
    auth_mail_handler::AuthMailHandler,
    auth_page_renderer::{AuthPage, AuthPageRenderer, FailureResultExt, PageErrors, PageResultExt},
    credential_handler::{CredentialHandler, TokenIssuance},
    identity_search_handler::{IdentitySearchQuery, MAX_SEARCH_RESULT_COUNT},
    user_session_handler::UserSessionHandler,
};
