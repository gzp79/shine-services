use crate::{
    app_state::AppState,
    handlers::{AuthPage, PageResultExt},
    models::{AuthError, AuthSession},
    routes::auth::AuthPageRequest,
    services::CsrfPurpose,
};
use axum::{extract::State, http::HeaderMap};
use serde::Deserialize;
use shine_infra::web::{
    extracts::{InputError, ValidatedForm},
    responses::ErrorResponse,
};
use url::Url;
use utoipa::ToSchema;
use validator::Validate;

/// Form fields of the account deletion. Optional fields shall be omitted, not sent empty.
#[derive(Deserialize, Validate, ToSchema, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DeleteUserParams {
    /// CSRF token of the session, issued for the `delete-user` purpose by `GET /api/auth/user/csrf`.
    csrf_token: String,
    /// User confirmation value, it must match the user name to proceed with the deletion.
    confirmation: Option<String>,
    #[schema(value_type=Option<String>)]
    redirect_url: Option<Url>,
    #[schema(value_type=Option<String>)]
    error_url: Option<Url>,
}

/// Delete he current user. This is not a soft delete, once executed there is no way back.
/// Note, it only deletes the user and login credentials, but not the data of the user.
#[utoipa::path(
    post,
    path = "/auth/delete",
    tag = "page",
    request_body(content = DeleteUserParams, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = OK, description="Html page to update clear client cookies and complete user deletion")
    )
)]
#[allow(
    clippy::result_large_err,
    reason = "Deletion success and validation errors return response pages."
)]
pub async fn delete_user(
    State(state): State<AppState>,
    auth_session: AuthSession,
    headers: HeaderMap,
    form: Result<ValidatedForm<DeleteUserParams>, ErrorResponse<InputError>>,
) -> Result<AuthPage, AuthPage> {
    let req = AuthPageRequest::new(&state, auth_session);

    req.validate_origin(&headers)?;
    let form = req.validate_form(form)?;
    req.validate_redirect_urls(&[("redirectUrl", form.redirect_url.as_ref())], form.error_url.as_ref())?;

    let user = req.require_login(form.error_url.as_ref())?;
    req.validate_csrf(CsrfPurpose::DeleteUser, &form.csrf_token, form.error_url.as_ref())?;
    form.confirmation
        .as_deref()
        .filter(|confirmation| *confirmation == user.name)
        .ok_or(AuthError::MissingConfirmation)
        .or_page(&req, form.error_url.as_ref())?;

    state
        .delete_user_handler()
        .delete_user(
            req.into_auth_session(),
            form.redirect_url.as_ref(),
            form.error_url.as_ref(),
        )
        .await
}
