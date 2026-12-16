//! Password hashing with Argon2id (security rules, section 3.1).
//!
//! Passwords are only ever stored as Argon2id PHC strings produced by the
//! `argon2` crate with its current recommended parameters; no home-grown
//! hashing and no fast hash (MD5/SHA) is used for passwords.

use std::sync::OnceLock;

use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Argon2, PasswordHash};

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
        hash_password("dummy-password-for-timing-equalization").unwrap_or_else(|_| String::new())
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
    fn rejects_malformed_stored_hash() {
        assert!(!verify_password("anything", "not-a-phc-hash"));
    }
}
