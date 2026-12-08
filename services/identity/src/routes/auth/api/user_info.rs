use crate::{app_state::AppState, models::IdentityKind};
use axum::{extract::State, Extension, Json};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shine_infra::{
    session::{CheckedCurrentUser, CurrentUser},
    web::{
        extracts::ValidatedQuery,
        responses::{IntoProblemResponse, Problem, ProblemConfig, ProblemResponse},
    },
};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;
use validator::Validate;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum GetUserInfoMode {
    Fast,
    Full,
    FullWithRefresh,
}

#[derive(Deserialize, Validate, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct QueryParams {
    #[into_params(default = "GetUserInfoMode::Fast")]
    method: Option<GetUserInfoMode>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CurrentUserInfoDetails {
    kind: IdentityKind,
    created_at: DateTime<Utc>,
    email: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CurrentUserInfo {
    user_id: Uuid,
    name: String,
    is_email_confirmed: bool,
    is_linked: bool,
    is_guest: bool,
    roles: Vec<String>,
    session_length: u64,
    remaining_session_time: u64,
    details: Option<CurrentUserInfoDetails>,
}

/// How long the session has been open and how long it still lives, in seconds.
fn session_times(user: &CurrentUser) -> (u64, u64) {
    let session_length = (Utc::now() - user.session_start).num_seconds().max(0) as u64;
    let remaining_session_time = (user.session_end - Utc::now()).num_seconds().max(0) as u64;
    (session_length, remaining_session_time)
}

impl CurrentUserInfo {
    /// What the session knows about its user, without any database read.
    pub(super) fn from_session(user: CurrentUser) -> Self {
        let (session_length, remaining_session_time) = session_times(&user);
        CurrentUserInfo {
            user_id: user.user_id,
            name: user.name,
            is_email_confirmed: user.is_email_confirmed,
            is_linked: user.is_linked,
            is_guest: !user.is_email_confirmed && !user.is_linked,
            roles: user.roles,
            session_length,
            remaining_session_time,
            details: None,
        }
    }
}

/// Get the information about the current user. The cookie is not accessible
/// from javascript, thus this endpoint can be used to get details about the current user.
#[utoipa::path(
    get,
    path = "/api/auth/user/info",
    tag = "auth",
    params(
        QueryParams
    ),
    responses(
        (status = OK, body = CurrentUserInfo)
    )
)]
pub async fn get_user_info(
    State(state): State<AppState>,
    Extension(problem_config): Extension<ProblemConfig>,
    user: CheckedCurrentUser,
    ValidatedQuery(query): ValidatedQuery<QueryParams>,
) -> Result<Json<CurrentUserInfo>, ProblemResponse> {
    let method = query.method.unwrap_or(GetUserInfoMode::Fast);

    let info = match method {
        // read the user info from the session
        GetUserInfoMode::Fast => CurrentUserInfo::from_session(user.into_user()),

        // read the user info from the database
        GetUserInfoMode::Full | GetUserInfoMode::FullWithRefresh => {
            let (session_length, remaining_session_time) = session_times(&user);
            let user_info = state
                .user_session_handler()
                .get_user_info(user.user_id)
                .await
                .map_err(|err| err.into_response(&problem_config))?
                .ok_or_else(|| {
                    Problem::not_found()
                        .with_instance_str(format!("{{identity_api}}/identities/{}", user.user_id))
                        .into_response(&problem_config)
                })?;

            if method == GetUserInfoMode::FullWithRefresh {
                state
                    .user_session_handler()
                    .refresh_user_session(user.user_id)
                    .await
                    .map_err(|err| err.into_response(&problem_config))?;
            }

            CurrentUserInfo {
                user_id: user_info.identity.id,
                name: user_info.identity.name,
                is_email_confirmed: user_info.identity.is_email_confirmed,
                is_linked: user_info.is_linked,
                is_guest: !user_info.identity.is_email_confirmed && !user_info.is_linked,
                session_length,
                remaining_session_time,
                roles: user_info.roles,
                details: Some(CurrentUserInfoDetails {
                    kind: user_info.identity.kind,
                    created_at: user_info.identity.created,
                    email: user_info.identity.email.map(|e| e.to_raw()),
                }),
            }
        }
    };

    Ok(Json(info))
}
