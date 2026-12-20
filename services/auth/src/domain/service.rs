//! Users, credentials, and session rotation.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    dao::{self, CreateRefreshTokenParams, CreateUserParams},
    domain::{
        audit, cursor, password, roles,
        tokens::{Signer, Tokens, hash_token, new_refresh_token},
    },
};
use payments_shared::platform::{
    authn::Role,
    errors::{AppError, Validation},
};

#[derive(Clone)]
pub struct Service {
    pool: PgPool,
    signer: Signer,
    refresh_ttl: Duration,
    dummy_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub created_at: DateTime<Utc>,
}

/// A user as the admin API sees them, including roles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedUser {
    pub id: Uuid,
    pub email: String,
    pub roles: Vec<String>,
    pub created_at: DateTime<Utc>,
}

/// One page of users for the admin API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserPage {
    pub users: Vec<ManagedUser>,
    pub next_cursor: Option<String>,
}

pub fn email_taken() -> AppError {
    AppError::conflict().detail("email already registered")
}

pub fn invalid_credentials() -> AppError {
    AppError::unauthenticated().detail("invalid email or password")
}

pub fn invalid_refresh_token() -> AppError {
    AppError::unauthenticated().detail("invalid refresh token")
}

pub fn user_not_found() -> AppError {
    AppError::not_found_message("user not found")
}

impl Service {
    pub async fn new(
        pool: PgPool,
        signer: Signer,
        refresh_ttl: Duration,
    ) -> Result<Self, AppError> {
        let dummy_hash = password::hash(&Uuid::new_v4().to_string()).await?;
        Ok(Self {
            pool,
            signer,
            refresh_ttl,
            dummy_hash,
        })
    }

    pub fn signer(&self) -> &Signer {
        &self.signer
    }

    /// Creates a user. Emails are unique without regard to case.
    pub async fn register(&self, email: &str, password: &str) -> Result<User, AppError> {
        let email = email.trim();
        let mut validation = Validation::new();
        if !valid_email(email) {
            validation.add("email", "must be an email address, like alice@example.com");
        }
        let length = password.chars().count();
        if !(12..=128).contains(&length) {
            validation.add("password", "must be 12 to 128 characters long");
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }

        let hash = password::hash(password).await?;
        let created = dao::create_user(
            &self.pool,
            CreateUserParams {
                email: email.to_owned(),
                password_hash: hash,
            },
        )
        .await;

        let row = match created {
            Ok(row) => row,
            Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("23505") => {
                return Err(email_taken());
            }
            Err(error) => return Err(AppError::internal(error).context("create user")),
        };
        Ok(to_user(row))
    }

    /// Checks an email and password, and starts a new refresh-token family.
    /// A wrong password and an unknown email look the same.
    pub async fn login(&self, email: &str, password: &str) -> Result<Tokens, AppError> {
        let found = dao::get_user_by_email(&self.pool, email.trim())
            .await
            .map_err(|error| AppError::internal(error).context("get user"))?;

        let Some(row) = found else {
            password::verify(password, &self.dummy_hash).await?;
            return Err(invalid_credentials());
        };
        if !password::verify(password, &row.password_hash).await? {
            return Err(invalid_credentials());
        }

        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| AppError::internal(error).context("acquire connection"))?;
        self.issue(&mut connection, row.id, Uuid::new_v4(), None)
            .await
    }

    /// Trades a refresh token for a new pair, retiring the old one. Reusing a
    /// retired token revokes its whole family.
    pub async fn refresh(&self, token: &str) -> Result<Tokens, AppError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| AppError::internal(error).context("begin"))?;
        let old = dao::get_refresh_token_for_update(&mut *transaction, &hash_token(token))
            .await
            .map_err(|error| AppError::internal(error).context("get refresh token"))?;

        let Some(old) = old else {
            return Err(invalid_refresh_token());
        };
        if old.revoked_at.is_some() || old.expires_at <= Utc::now() {
            return Err(invalid_refresh_token());
        }
        if old.rotated_at.is_some() {
            let revoked = dao::revoke_family(&mut *transaction, old.family_id)
                .await
                .map_err(|error| AppError::internal(error).context("revoke family"))?;
            transaction
                .commit()
                .await
                .map_err(|error| AppError::internal(error).context("commit"))?;
            tracing::warn!(
                user_id = %old.user_id,
                family_id = %old.family_id,
                revoked,
                "refresh token reused, family revoked"
            );
            return Err(invalid_refresh_token());
        }

        dao::rotate_refresh_token(&mut *transaction, old.id)
            .await
            .map_err(|error| AppError::internal(error).context("rotate refresh token"))?;
        let tokens = self
            .issue(&mut transaction, old.user_id, old.family_id, Some(old.id))
            .await?;
        transaction
            .commit()
            .await
            .map_err(|error| AppError::internal(error).context("commit"))?;
        Ok(tokens)
    }

    /// Ends the session a refresh token belongs to. An unknown token is fine.
    pub async fn logout(&self, token: &str) -> Result<(), AppError> {
        dao::revoke_family_of(&self.pool, &hash_token(token))
            .await
            .map_err(|error| AppError::internal(error).context("revoke family"))?;
        Ok(())
    }

    pub async fn user(&self, id: Uuid) -> Result<User, AppError> {
        let row = dao::get_user(&self.pool, id)
            .await
            .map_err(|error| AppError::internal(error).context("get user"))?;
        match row {
            Some(row) => Ok(to_user(row)),
            None => Err(user_not_found()),
        }
    }

    /// Returns one user with roles for admin checks.
    pub async fn is_admin(&self, id: Uuid) -> Result<bool, AppError> {
        let row = dao::get_user(&self.pool, id)
            .await
            .map_err(|error| AppError::internal(error).context("get user"))?;
        Ok(row.is_some_and(|row| row.roles.iter().any(|role| role == Role::Admin.as_str())))
    }

    /// Lists users, newest first, with an opaque keyset cursor.
    pub async fn list_users(
        &self,
        query: &str,
        role: &str,
        cursor: Option<&str>,
        limit: i64,
    ) -> Result<UserPage, AppError> {
        let query = query.trim();
        let role = role.trim();
        let mut validation = Validation::new();
        if query.chars().count() > 254 {
            validation.add("query", "must be at most 254 characters");
        }
        if !role.is_empty() && role != "none" && Role::parse(role).is_none() {
            validation.add("role", "must be admin, reviewer, or none");
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }
        let limit = roles::page_limit(limit)?;
        let after = match cursor.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => Some(cursor::decode(value)?),
            None => None,
        };
        let mut rows = dao::list_users(
            &self.pool,
            dao::ListUsersParams {
                query: query.to_owned(),
                role: role.to_owned(),
                after,
                limit: limit + 1,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("list users"))?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next_cursor = has_more
            .then(|| {
                rows.last()
                    .map(|row| cursor::encode(row.created_at, row.id))
            })
            .flatten();
        Ok(UserPage {
            users: rows.into_iter().map(to_managed).collect(),
            next_cursor,
        })
    }

    /// Lists recorded sensitive actions, newest first, with an opaque keyset cursor.
    pub async fn list_audit(
        &self,
        filter: audit::Filter,
        cursor: Option<&str>,
        limit: i64,
    ) -> Result<audit::Page, AppError> {
        let query = filter.query.trim().to_owned();
        let action = filter.action.trim().to_owned();
        let mut validation = Validation::new();
        if query.chars().count() > 254 {
            validation.add("query", "must be at most 254 characters");
        }
        if action.chars().count() > 128 {
            validation.add("action", "must be at most 128 characters");
        }
        if let (Some(from), Some(to)) = (filter.from, filter.to)
            && from > to
        {
            validation.add("to", "must be at or after from");
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }
        let limit = roles::page_limit(limit)?;
        let after = match cursor.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => Some(audit::decode(value)?),
            None => None,
        };
        let mut rows = dao::audit::list_audit(
            &self.pool,
            &query,
            &action,
            filter.from,
            filter.to,
            after,
            limit + 1,
        )
        .await
        .map_err(|error| AppError::internal(error).context("list audit log"))?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next_cursor = has_more
            .then(|| rows.last().map(|row| audit::encode(row.at, row.id)))
            .flatten();
        Ok(audit::Page {
            entries: rows
                .into_iter()
                .map(|row| audit::Entry {
                    id: row.id,
                    at: row.at,
                    actor: row.actor,
                    action: row.action,
                    target: row.target,
                    details: row.details,
                    client: row.client,
                    request_id: row.request_id,
                    trace_id: row.trace_id,
                })
                .collect(),
            next_cursor,
        })
    }

    /// Replaces a user's roles, recording who changed them and from what.
    pub async fn set_roles(
        &self,
        actor: Uuid,
        target: Uuid,
        roles: &[String],
    ) -> Result<ManagedUser, AppError> {
        if actor == target {
            return Err(AppError::forbidden().detail("cannot change your own roles"));
        }
        update_roles(&self.pool, &actor.to_string(), target, roles).await
    }

    /// Grants roles by email for bootstrap and recovery operations.
    pub async fn set_roles_by_email(
        &self,
        email: &str,
        roles: &[String],
    ) -> Result<ManagedUser, AppError> {
        set_roles_by_email(&self.pool, email, roles).await
    }

    async fn issue(
        &self,
        connection: &mut PgConnection,
        user_id: Uuid,
        family: Uuid,
        parent: Option<Uuid>,
    ) -> Result<Tokens, AppError> {
        let row = dao::get_user(&mut *connection, user_id)
            .await
            .map_err(|error| AppError::internal(error).context("get user"))?
            .ok_or_else(user_not_found)?;

        let now = Utc::now();
        let access = self
            .signer
            .issue(user_id, now, &row.roles)
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
        let refresh = new_refresh_token();
        let expires_at = now + chrono::Duration::seconds(self.refresh_ttl.as_secs() as i64);

        dao::create_refresh_token(
            &mut *connection,
            CreateRefreshTokenParams {
                user_id,
                token_hash: hash_token(&refresh).to_vec(),
                family_id: family,
                parent_id: parent,
                expires_at,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("store refresh token"))?;

        Ok(Tokens {
            access,
            expires_in: self.signer.ttl(),
            refresh,
        })
    }
}

fn to_user(user: dao::UserRecord) -> User {
    User {
        id: user.id,
        email: user.email,
        created_at: user.created_at,
    }
}

fn to_managed(user: dao::UserRecord) -> ManagedUser {
    ManagedUser {
        id: user.id,
        email: user.email,
        roles: user.roles,
        created_at: user.created_at,
    }
}

fn valid_email(email: &str) -> bool {
    if email.is_empty() || email.len() > 254 || email.chars().any(char::is_whitespace) {
        return false;
    }
    let mut parts = email.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

/// Grants roles by email without constructing a full service. Used by bootstrap.
pub async fn set_roles_by_email(
    pool: &PgPool,
    email: &str,
    roles: &[String],
) -> Result<ManagedUser, AppError> {
    let row = dao::get_user_by_email(pool, email.trim())
        .await
        .map_err(|error| AppError::internal(error).context("get user by email"))?
        .ok_or_else(user_not_found)?;
    update_roles(pool, "cli", row.id, roles).await
}

async fn update_roles(
    pool: &PgPool,
    actor: &str,
    target: Uuid,
    roles: &[String],
) -> Result<ManagedUser, AppError> {
    let normalized = roles::normalize(roles)?;
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| AppError::internal(error).context("begin"))?;
    let before = dao::get_user_for_update(&mut *transaction, target)
        .await
        .map_err(|error| AppError::internal(error).context("lock user"))?
        .ok_or_else(user_not_found)?;
    let updated = dao::update_user_roles(&mut *transaction, target, &normalized)
        .await
        .map_err(|error| AppError::internal(error).context("update user roles"))?
        .ok_or_else(user_not_found)?;
    dao::audit::record(
        &mut *transaction,
        dao::audit::Event::new(
            actor.to_owned(),
            "user.roles.set",
            target.to_string(),
            json!({"before": before.roles, "after": normalized}),
        ),
    )
    .await?;
    transaction
        .commit()
        .await
        .map_err(|error| AppError::internal(error).context("commit"))?;
    Ok(to_managed(updated))
}
