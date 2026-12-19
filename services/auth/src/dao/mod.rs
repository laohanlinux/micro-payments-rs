//! Data access for the auth service's PostgreSQL tables.

pub mod audit;
pub mod refresh_token;
pub mod user;

pub use refresh_token::{
    CreateRefreshTokenParams, RefreshTokenRecord, create_refresh_token,
    get_refresh_token_for_update, revoke_family, revoke_family_of, rotate_refresh_token,
};
pub use user::{
    CreateUserParams, ListUsersParams, UserRecord, create_user, get_user, get_user_by_email,
    get_user_for_update, list_users, update_user_roles,
};
