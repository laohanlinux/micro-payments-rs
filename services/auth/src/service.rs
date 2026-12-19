//! Users, credentials, and session rotation.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    password,
    tokens::{Signer, hash_token, new_refresh_token},
};
use micro_payments_rs::{
    db::auth::{self as authdb, CreateRefreshTokenParams, CreateUserParams},
    platform::errors::{AppError, Validation},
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub access: String,
    pub expires_in: Duration,
    pub refresh: String,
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
        let created = authdb::create_user(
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
        let found = authdb::get_user_by_email(&self.pool, email.trim())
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
        let old = authdb::get_refresh_token_for_update(&mut *transaction, &hash_token(token))
            .await
            .map_err(|error| AppError::internal(error).context("get refresh token"))?;

        let Some(old) = old else {
            return Err(invalid_refresh_token());
        };
        if old.revoked_at.is_some() || old.expires_at <= Utc::now() {
            return Err(invalid_refresh_token());
        }
        if old.rotated_at.is_some() {
            let revoked = authdb::revoke_family(&mut *transaction, old.family_id)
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

        authdb::rotate_refresh_token(&mut *transaction, old.id)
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
        authdb::revoke_family_of(&self.pool, &hash_token(token))
            .await
            .map_err(|error| AppError::internal(error).context("revoke family"))?;
        Ok(())
    }

    pub async fn user(&self, id: Uuid) -> Result<User, AppError> {
        let row = authdb::get_user(&self.pool, id)
            .await
            .map_err(|error| AppError::internal(error).context("get user"))?;
        match row {
            Some(row) => Ok(to_user(row)),
            None => Err(user_not_found()),
        }
    }

    async fn issue(
        &self,
        connection: &mut PgConnection,
        user_id: Uuid,
        family: Uuid,
        parent: Option<Uuid>,
    ) -> Result<Tokens, AppError> {
        let row = authdb::get_user(&mut *connection, user_id)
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

        authdb::create_refresh_token(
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

fn to_user(user: authdb::User) -> User {
    User {
        id: user.id,
        email: user.email,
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
