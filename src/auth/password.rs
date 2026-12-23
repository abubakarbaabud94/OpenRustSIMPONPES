//! Argon2 password hashing with the crate's default parameters.

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

/// Longest password accepted, in bytes, so that hashing one stays cheap.
pub const MAX_BYTES: usize = 1024;
/// Shown when a new password is longer than [`MAX_BYTES`].
pub const TOO_LONG: &str = "Password terlalu panjang (maksimal 1024 karakter).";

/// Returns a PHC string containing a random salt. This is CPU heavy.
pub fn hash(password: &str) -> anyhow::Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|error| anyhow::anyhow!("failed to hash password: {error}"))
}

/// False for a wrong password and for a malformed hash. This is CPU heavy.
pub fn verify(password: &str, hash: &str) -> bool {
    Argon2::default()
        .verify_password(password.as_bytes(), hash)
        .is_ok()
}
