use shine_infra::session::{roles, CorePermissions, CurrentUser, PermissionSet};

/// The permissions of the identity service.
pub mod permissions {
    /// Allow to query the general information of an identity
    pub const READ_ANY_IDENTITY: &str = "ReadAnyIdentity";
    /// Allow to get the roles of any user
    pub const READ_ANY_USER_ROLE: &str = "ReadAnyUserRole";
    /// Allow to update the roles of any user
    pub const UPDATE_ANY_USER_ROLE: &str = "UpdateAnyUserRole";
    /// Allow purging old guest users
    pub const PURGE_GUEST_USERS: &str = "PurgeGuestUsers";
}

/// Maps the roles of a user to the permissions of the identity service.
#[derive(Default)]
pub struct PermissionService;

impl PermissionService {
    pub fn new() -> Self {
        Self
    }

    /// The permissions of the user: the core permissions of all the services plus the ones of the identity service.
    pub fn get_permissions(&self, user: &CurrentUser) -> PermissionSet {
        let mut permission = user.core_permissions();

        for role in &user.roles {
            match role.as_str() {
                roles::SUPER_ADMIN => {
                    permission.add(permissions::READ_ANY_IDENTITY);
                    permission.add(permissions::READ_ANY_USER_ROLE);
                    permission.add(permissions::UPDATE_ANY_USER_ROLE);
                    permission.add(permissions::PURGE_GUEST_USERS);
                }
                roles::USER_ADMIN => {
                    permission.add(permissions::READ_ANY_IDENTITY);
                    permission.add(permissions::READ_ANY_USER_ROLE);
                }
                _ => {}
            };
        }

        permission
    }
}

#[cfg(test)]
#[path = "./permission_service_test.rs"]
mod permission_service_test;
