//! Password hashing with Argon2id (security rules, section 3.1).
//!
//! Passwords are only ever stored as Argon2id PHC strings produced by the
//! `argon2` crate with its current recommended parameters; no home-grown
//! hashing and no fast hash (MD5/SHA) is used for passwords.

use std::sync::OnceLock;

use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Argon2, PasswordHash};

/// Minimum password length from the shared validation rules.
pub const MIN_PASSWORD_LENGTH: usize = 8;

/// Upper bound so a multi-megabyte "password" cannot turn Argon2 hashing
/// into a denial-of-service vector.
pub const MAX_PASSWORD_LENGTH: usize = 128;

/// Passwords rejected outright as too common (security rules, section 3.1).
/// A short built-in list for GĐ1; a breached-password corpus check can
/// replace it later without changing the API surface.
const COMMON_PASSWORDS: &[&str] = &[
    "12345678",
    "123456789",
    "1234567890",
    "password",
    "password1",
    "password123",
    "qwerty123",
    "11111111",
    "00000000",
    "iloveyou",
    "matkhau123",
    "12345678a",
];

/// Validates a newly chosen password against the shared policy: length,
/// common-password blocklist, and not trivially derived from the account's
/// own email local part or full name. Returns a short technical reason the
/// caller maps to `PASSWORD_TOO_WEAK`.
pub fn validate_new_password(
    password: &str,
    email: &str,
    full_name: &str,
) -> Result<(), &'static str> {
    let length = password.chars().count();
    if length < MIN_PASSWORD_LENGTH {
        return Err("Password must be at least 8 characters long.");
    }
    if length > MAX_PASSWORD_LENGTH {
        return Err("Password must be at most 128 characters long.");
    }
    let lowered = password.to_lowercase();
    if COMMON_PASSWORDS.contains(&lowered.as_str()) {
        return Err("Password is too common.");
    }
    let email_local = email.split('@').next().unwrap_or_default().to_lowercase();
    if !email_local.is_empty() && lowered == email_local {
        return Err("Password must not match the account email.");
    }
    let normalized_name = full_name
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>();
    let normalized_password = lowered
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>();
    if !normalized_name.is_empty() && normalized_password == normalized_name {
        return Err("Password must not match the account name.");
    }
    Ok(())
}

/// Hashes a new password for storage in `users.password_hash`.
pub fn hash_password(password: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|error| format!("password hashing failed: {error}"))
}

/// Verifies a password against a stored PHC hash. A malformed stored hash
/// is treated as a mismatch instead of an error so login responses stay
/// indistinguishable.
pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Runs a throwaway verification so a login attempt for an unknown or
/// ambiguous account costs the same Argon2 work as a wrong password,
/// keeping response timing from revealing whether the account exists.
pub fn verify_against_dummy(password: &str) {
    static DUMMY_HASH: OnceLock<String> = OnceLock::new();
    let dummy = DUMMY_HASH.get_or_init(|| {
        // Random throwaway password: the dummy hash exists only to burn
        // the same Argon2 work as a real verification, so no fixed
        // credential-like value is ever hashed here.
        let throwaway: [u8; 32] = rand::random();
        let throwaway = throwaway.iter().fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        });
        hash_password(&throwaway).unwrap_or_else(|_| String::new())
    });
    let _ = verify_password(password, dummy);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_with_argon2id_and_verifies() {
        let hash = hash_password("correct horse battery staple").unwrap();
        assert!(hash.starts_with("$argon2id$"), "unexpected hash: {hash}");
        assert!(verify_password("correct horse battery staple", &hash));
        assert!(!verify_password("wrong password", &hash));
    }

    #[test]
    fn validates_new_password_policy() {
        assert!(validate_new_password("short", "a@b.c", "Nguyen Van A").is_err());
        assert!(validate_new_password("password123", "a@b.c", "Nguyen Van A").is_err());
        assert!(validate_new_password("PASSWORD123", "a@b.c", "Nguyen Van A").is_err());
        assert!(
            validate_new_password("nguyenvana", "a@b.c", "Nguyen Van A").is_err(),
            "password matching the account name must be rejected"
        );
        assert!(
            validate_new_password("teacher01", "teacher01@example.com", "Nguyen Van A").is_err(),
            "password matching the email local part must be rejected"
        );
        assert!(validate_new_password("correct horse 9", "a@b.c", "Nguyen Van A").is_ok());
        assert!(validate_new_password(&"x".repeat(129), "a@b.c", "Nguyen Van A").is_err());
    }

    #[test]
    fn rejects_malformed_stored_hash() {
        assert!(!verify_password("anything", "not-a-phc-hash"));
    }
}
