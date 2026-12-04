use crate::{app_config::AuthConfig, app_state::AppState, services::PermissionService};
use ring::digest;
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
    pub fn require_permission_with_api_key(
        &self,
        user: &CurrentUser,
        api_key: Option<&str>,
        permission: &'static str,
    ) -> Result<(), PermissionError> {
        match (api_key, &self.auth_config.super_user_api_key_hash) {
            (Some(api_key), Some(api_key_hash)) => {
                tracing::trace!("Using api key");

                // A fast hash is enough as the key is a long random secret, a slow (password) hash would only let the
                // clients burn CPU.
                if hash_api_key(api_key).eq_ignore_ascii_case(api_key_hash) {
                    Ok(())
                } else {
                    Err(PermissionError::MissingPermission(permission))
                }
            }
            _ => {
                tracing::trace!("Using cookie");
                self.require_permission(user, permission)
            }
        }
    }
}

fn hash_api_key(api_key: &str) -> String {
    hex::encode(digest::digest(&digest::SHA256, api_key.as_bytes()))
}

impl AppState {
    pub fn permission_handler(&self) -> PermissionHandler<'_> {
        PermissionHandler::new(self.auth_config(), self.permission_service())
    }
}

#[cfg(test)]
#[path = "permission_handler_test.rs"]
mod permission_handler_test;
