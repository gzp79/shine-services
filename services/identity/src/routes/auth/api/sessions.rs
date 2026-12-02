use crate::{app_state::AppState, routes::auth::api::user_info::CurrentUserInfo};
use axum::{extract::State, Extension, Json};
use chrono::{DateTime, Utc};
use serde::Serialize;
use shine_infra::{
    session::{CheckedCurrentUser, UserSessionError},
    web::responses::{IntoProblemResponse, ProblemConfig, ProblemResponse},
};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSession {
    user_id: Uuid,
    fingerprint: String,
    token_hash: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    agent: String,
    country: Option<String>,
    region: Option<String>,
    city: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSessions {
    sessions: Vec<ActiveSession>,
}

#[utoipa::path(
    get,
    path = "/api/auth/user/sessions",
    tag = "auth",
    responses(
        (status = OK, body = ActiveSessions)
    )
)]
pub async fn list_sessions(
    State(state): State<AppState>,
    Extension(problem_config): Extension<ProblemConfig>,
    user: CheckedCurrentUser,
) -> Result<Json<ActiveSessions>, ProblemResponse> {
    let sessions = state
        .session_service()
        .find_all(user.user_id)
        .await
        .map_err(|err| err.into_response(&problem_config))?
        .into_iter()
        .map(|s| ActiveSession {
            user_id: user.user_id,
            fingerprint: s.info.fingerprint,
            token_hash: s.info.key_hash,
            created_at: s.info.created_at,
            expires_at: s.expire_at,
            agent: s.info.site_info.agent,
            country: s.info.site_info.country,
            region: s.info.site_info.region,
            city: s.info.site_info.city,
        })
        .collect();
    Ok(Json(ActiveSessions { sessions }))
}

/// Keep the current session alive. The client calls it on a timer while the user is active: it is the only
/// request that extends a session. The session cookie is not changed; the response is the current user info, with
/// the user data taken from the database and the time left in the session.
#[utoipa::path(
    post,
    path = "/api/auth/user/session/refresh",
    tag = "auth",
    responses(
        (status = OK, body = CurrentUserInfo)
    )
)]
pub async fn refresh_session(
    State(state): State<AppState>,
    Extension(problem_config): Extension<ProblemConfig>,
    user: CheckedCurrentUser,
) -> Result<Json<CurrentUserInfo>, ProblemResponse> {
    let refreshed = state
        .user_session_handler()
        .refresh_session(user.user_id, &user.key)
        .await
        .map_err(|err| err.into_response(&problem_config))?
        .ok_or_else(|| UserSessionError::SessionExpired.into_response(&problem_config))?;
    Ok(Json(CurrentUserInfo::from_session(refreshed)))
}
