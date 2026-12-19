//! Argon2id password hashing, in the PHC string format the Go service uses.

use std::sync::OnceLock;

use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::{PasswordHasher as _, PasswordVerifier as _, phc::PasswordHash},
};
use tokio::sync::Semaphore;

use micro_payments_rs::platform::errors::AppError;

const MEMORY_KIB: u32 = 64 * 1024;
const PASSES: u32 = 3;
const LANES: u32 = 4;
const KEY_LEN: usize = 32;
const SALT_LEN: usize = 16;

static HASH_SLOTS: OnceLock<Semaphore> = OnceLock::new();

pub async fn hash(password: &str) -> Result<String, AppError> {
    let password = password.to_owned();
    run(move || {
        let mut salt = [0_u8; SALT_LEN];
        getrandom::fill(&mut salt)
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
        Ok(argon()
            .hash_password_with_salt(password.as_bytes(), &salt)
            .map_err(malformed)?
            .to_string())
    })
    .await
}

pub async fn verify(password: &str, encoded: &str) -> Result<bool, AppError> {
    let password = password.to_owned();
    let encoded = encoded.to_owned();
    run(move || {
        let parsed = PasswordHash::new(&encoded).map_err(malformed)?;
        Ok(argon()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok())
    })
    .await
}

fn argon() -> Argon2<'static> {
    let params = Params::new(MEMORY_KIB, PASSES, LANES, Some(KEY_LEN))
        .expect("the fixed Argon2 parameters are valid");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

fn slots() -> &'static Semaphore {
    HASH_SLOTS.get_or_init(|| {
        let parallel = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1);
        Semaphore::new(parallel)
    })
}

async fn run<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let permit = slots()
        .acquire()
        .await
        .map_err(|_| AppError::internal(std::io::Error::other("password hash slots closed")))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(AppError::internal)?
}

fn malformed(error: impl std::fmt::Display) -> AppError {
    AppError::internal(std::io::Error::other(format!(
        "malformed password hash: {error}"
    )))
}
