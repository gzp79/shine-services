use crate::services::{permissions, PermissionService};
use chrono::{Duration, Utc};
use ring::rand::SystemRandom;
use shine_infra::session::{permissions as core_permissions, roles, CurrentUser, SessionKey};
use shine_test::test;
use uuid::Uuid;

fn user_with(roles: &[&str]) -> CurrentUser {
    CurrentUser {
        user_id: Uuid::new_v4(),
        key: SessionKey::new_random(&SystemRandom::new()).unwrap(),
        session_start: Utc::now(),
        session_end: Utc::now() + Duration::hours(1),
        name: "user".to_string(),
        is_email_confirmed: false,
        is_linked: false,
        roles: roles.iter().map(|r| r.to_string()).collect(),
        fingerprint: "fingerprint".to_string(),
    }
}

const IDENTITY_PERMISSIONS: [&str; 4] = [
    permissions::READ_ANY_IDENTITY,
    permissions::READ_ANY_USER_ROLE,
    permissions::UPDATE_ANY_USER_ROLE,
    permissions::PURGE_GUEST_USERS,
];

#[test]
fn user_without_role_has_no_permission() {
    let set = PermissionService::new().get_permissions(&user_with(&[]));

    for permission in IDENTITY_PERMISSIONS {
        assert!(set.check(permission).is_err(), "{permission}");
    }
}

#[test]
fn unknown_role_has_no_permission() {
    let set = PermissionService::new().get_permissions(&user_with(&["SomethingElse"]));

    for permission in IDENTITY_PERMISSIONS {
        assert!(set.check(permission).is_err(), "{permission}");
    }
}

#[test]
fn user_admin_can_read_but_not_change() {
    let set = PermissionService::new().get_permissions(&user_with(&[roles::USER_ADMIN]));

    assert!(set.check(permissions::READ_ANY_IDENTITY).is_ok());
    assert!(set.check(permissions::READ_ANY_USER_ROLE).is_ok());
    assert!(set.check(permissions::UPDATE_ANY_USER_ROLE).is_err());
    assert!(set.check(permissions::PURGE_GUEST_USERS).is_err());
}

#[test]
fn super_admin_has_every_permission_including_the_core_ones() {
    let set = PermissionService::new().get_permissions(&user_with(&[roles::SUPER_ADMIN]));

    for permission in IDENTITY_PERMISSIONS {
        assert!(set.check(permission).is_ok(), "{permission}");
    }
    assert!(set.check(core_permissions::READ_TRACE).is_ok());
    assert!(set.check(core_permissions::UPDATE_TRACE).is_ok());
}

#[test]
fn permissions_of_all_roles_are_combined() {
    let set = PermissionService::new().get_permissions(&user_with(&[roles::USER_ADMIN, roles::SUPER_ADMIN]));

    for permission in IDENTITY_PERMISSIONS {
        assert!(set.check(permission).is_ok(), "{permission}");
    }
}
