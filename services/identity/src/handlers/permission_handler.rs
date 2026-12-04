use crate::{app_config::AuthConfig, app_state::AppState, services::PermissionService};
use shine_infra::session::{CurrentUser, PermissionError};

/// Handler for the permission checks of the routes.
pub struct PermissionHandler<'a> {
    auth_config: &'a AuthConfig,
    permission_service: &'a PermissionService,
}

impl<'a> PermissionHandler<'a> {
    pub fn new(auth_config: &'a AuthConfig, permission_service: &'a PermissionService) -> Self {
        Self {
            auth_config,
            permission_service,
        }
    }

    /// Require the permission by the roles of the user.
    pub fn require_permission(&self, user: &CurrentUser, permission: &'static str) -> Result<(), PermissionError> {
        self.permission_service.get_permissions(user).require(permission)
    }

    /// Require the permission. When an api key is given and the super user api key is configured, the key decides,
    /// otherwise the roles of the user do.
    pub async fn require_permission_with_api_key(
        &self,
        user: &CurrentUser,
        api_key: Option<String>,
        permission: &'static str,
    ) -> Result<(), PermissionError> {
        match (api_key, &self.auth_config.super_user_api_key_hash) {
            (Some(api_key), Some(api_key_hash)) => {
                tracing::trace!("Using api key");
                Self::verify_api_key(api_key, api_key_hash.clone(), permission).await
            }
            _ => {
                tracing::trace!("Using cookie");
                self.require_permission(user, permission)
            }
        }
    }

    /// Bcrypt is CPU heavy, the verification runs on the blocking pool not to stall the async workers.
    async fn verify_api_key(
        api_key: String,
        api_key_hash: String,
        permission: &'static str,
    ) -> Result<(), PermissionError> {
        let is_valid = tokio::task::spawn_blocking(move || bcrypt::verify(api_key, &api_key_hash).unwrap_or(false))
            .await
            .unwrap_or(false);

        if is_valid {
            Ok(())
        } else {
            Err(PermissionError::MissingPermission(permission))
        }
    }
}

impl AppState {
    pub fn permission_handler(&self) -> PermissionHandler<'_> {
        PermissionHandler::new(self.auth_config(), self.permission_service())
    }
}
