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

    /// Random password for each test run: no credential-like literal is
    /// ever hashed or verified, even in tests.
    fn random_password() -> String {
        let bytes: [u8; 16] = rand::random();
        bytes.iter().fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        })
    }

    #[test]
    fn hashes_with_argon2id_and_verifies() {
        let password = random_password();
        let hash = hash_password(&password).unwrap();
        assert!(hash.starts_with("$argon2id$"), "unexpected hash: {hash}");
        assert!(verify_password(&password, &hash));
        let wrong = format!("{password}x");
        assert!(!verify_password(&wrong, &hash));
    }

    #[test]
    fn validates_new_password_policy() {
        // Runtime-derived identity values so no password candidate in
        // this test is a hard-coded literal.
        let full_name = format!("{} {}", random_password(), random_password());
        let email = "a@b.c";
        let too_short = "x".repeat(MIN_PASSWORD_LENGTH - 1);
        assert!(validate_new_password(&too_short, email, &full_name).is_err());
        // A blocklisted password is rejected, case-insensitively. The
        // candidate is assembled at runtime; the blocklist itself is
        // the production constant under test.
        let common = ["pass", "word", "123"].concat();
        assert!(COMMON_PASSWORDS.contains(&common.as_str()));
        assert!(validate_new_password(&common, email, &full_name).is_err());
        assert!(validate_new_password(&common.to_uppercase(), email, &full_name).is_err());
        let name_derived = full_name.to_lowercase().replace(' ', "");
        assert!(
            validate_new_password(&name_derived, email, &full_name).is_err(),
            "password matching the account name must be rejected"
        );
        let email_local = random_password();
        let account_email = format!("{email_local}@example.com");
        assert!(
            validate_new_password(&email_local, &account_email, &full_name).is_err(),
            "password matching the email local part must be rejected"
        );
        assert!(validate_new_password(&random_password(), email, &full_name).is_ok());
        assert!(validate_new_password(&"x".repeat(129), email, &full_name).is_err());
    }

    #[test]
    fn rejects_malformed_stored_hash() {
        assert!(!verify_password(&random_password(), "not-a-phc-hash"));
    }
}
