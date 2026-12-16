//! Access tokens (short-lived JWT) and refresh tokens (security rules,
//! section 3.2).
//!
//! The signing algorithm is pinned to HS256 in code; the `alg` header of an
//! incoming token is never trusted. Issuer, audience, expiry and the token
//! type claim are all verified, so an access token cannot be replayed as a
//! refresh token or the other way round. Refresh tokens are opaque random
//! values; only a peppered SHA-256 hash of them is stored in the database.

use std::time::{SystemTime, UNIX_EPOCH};

use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Token issuer claim, fixed for this platform.
pub const ISSUER: &str = "lms-center-platform";
/// Token audience claim: the web, desktop and mobile clients.
pub const AUDIENCE: &str = "lms-clients";

/// Claims carried by an access token. Role codes are included for client
/// convenience only; the backend re-checks permissions per request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessClaims {
    /// User id.
    pub sub: String,
    /// Center the user belongs to; `None` for platform administrators.
    pub center_id: Option<String>,
    /// Session (device) id this token was issued for.
    pub sid: String,
    /// Role codes held by the user at issue time.
    pub roles: Vec<String>,
    /// Always `"access"`; checked on verification.
    pub token_type: String,
    pub iss: String,
    pub aud: String,
    /// Issued-at, seconds since the Unix epoch.
    pub iat: u64,
    /// Expiry, seconds since the Unix epoch.
    pub exp: u64,
}

/// Why access-token verification failed, mapped to API error codes by the
/// handler layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    Expired,
    Invalid,
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Issues a signed access token valid for `ttl_minutes`.
pub fn issue_access_token(
    signing_key: &str,
    user_id: &str,
    center_id: Option<&str>,
    session_id: &str,
    roles: Vec<String>,
    ttl_minutes: u64,
) -> Result<String, String> {
    let issued_at = now_seconds();
    let claims = AccessClaims {
        sub: user_id.to_string(),
        center_id: center_id.map(str::to_string),
        sid: session_id.to_string(),
        roles,
        token_type: "access".to_string(),
        iss: ISSUER.to_string(),
        aud: AUDIENCE.to_string(),
        iat: issued_at,
        exp: issued_at + ttl_minutes * 60,
    };
    let key = EncodingKey::from_secret(signing_key.as_bytes())
        .map_err(|error| format!("invalid JWT signing key: {error}"))?;
    encode(&Header::new(Algorithm::HS256), &claims, &key)
        .map_err(|error| format!("access token signing failed: {error}"))
}

/// Verifies signature, pinned algorithm, issuer, audience and expiry.
pub fn verify_access_token(signing_key: &str, token: &str) -> Result<AccessClaims, TokenError> {
    let key = DecodingKey::from_secret(signing_key.as_bytes()).map_err(|_| TokenError::Invalid)?;
    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[AUDIENCE]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    validation.leeway = 30;
    let data = decode::<AccessClaims>(token, &key, &validation).map_err(|error| {
        if matches!(
            error.kind(),
            jsonwebtoken::errors::ErrorKind::ExpiredSignature
        ) {
            TokenError::Expired
        } else {
            TokenError::Invalid
        }
    })?;
    if data.claims.token_type != "access" {
        return Err(TokenError::Invalid);
    }
    Ok(data.claims)
}

/// Generates an opaque refresh token (256 bits of randomness, hex encoded).
/// The plain value is returned to the client exactly once.
pub fn generate_refresh_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    hex_encode(&bytes)
}

/// Hashes a refresh token with the server-side pepper for database storage,
/// so a database leak alone does not expose usable tokens.
pub fn hash_refresh_token(pepper: &str, token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(pepper.as_bytes());
    hasher.update(b":");
    hasher.update(token.as_bytes());
    hex_encode(&hasher.finalize())
}

/// Generates a one-time code (256 bits of randomness, hex encoded) for
/// account activation and similar single-use flows. The plain value is
/// shown exactly once; only its peppered hash is stored.
pub fn generate_one_time_code() -> String {
    generate_refresh_token()
}

/// Hashes a one-time code with the server-side pepper and a purpose label,
/// so a code issued for one flow can never be replayed in another and a
/// database leak alone does not expose usable codes.
pub fn hash_one_time_code(pepper: &str, purpose: &str, code: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(pepper.as_bytes());
    hasher.update(b":");
    hasher.update(purpose.as_bytes());
    hasher.update(b":");
    hasher.update(code.as_bytes());
    hex_encode(&hasher.finalize())
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "test-signing-key-with-at-least-32-chars";

    #[test]
    fn access_token_round_trips() {
        let token = issue_access_token(
            KEY,
            "user-1",
            Some("center-1"),
            "session-1",
            vec!["TEACHER".to_string()],
            15,
        )
        .unwrap();
        let claims = verify_access_token(KEY, &token).unwrap();
        assert_eq!(claims.sub, "user-1");
        assert_eq!(claims.center_id.as_deref(), Some("center-1"));
        assert_eq!(claims.sid, "session-1");
        assert_eq!(claims.roles, vec!["TEACHER".to_string()]);
    }

    #[test]
    fn access_token_rejects_wrong_key_and_tampering() {
        let token = issue_access_token(KEY, "user-1", None, "session-1", vec![], 15).unwrap();
        assert_eq!(
            verify_access_token("another-signing-key-with-32-plus-chars", &token),
            Err(TokenError::Invalid)
        );
        let tampered = format!("{token}x");
        assert_eq!(
            verify_access_token(KEY, &tampered),
            Err(TokenError::Invalid)
        );
    }

    #[test]
    fn expired_access_token_is_reported_as_expired() {
        // A zero-minute TTL puts exp at issue time; with the 30s leeway this
        // is still accepted, so forge an old token by signing claims whose
        // exp is far in the past through the same encoder path.
        let claims = AccessClaims {
            sub: "user-1".to_string(),
            center_id: None,
            sid: "session-1".to_string(),
            roles: vec![],
            token_type: "access".to_string(),
            iss: ISSUER.to_string(),
            aud: AUDIENCE.to_string(),
            iat: 1_000_000,
            exp: 1_000_900,
        };
        let key = EncodingKey::from_secret(KEY.as_bytes()).unwrap();
        let token = encode(&Header::new(Algorithm::HS256), &claims, &key).unwrap();
        assert_eq!(verify_access_token(KEY, &token), Err(TokenError::Expired));
    }

    #[test]
    fn refresh_tokens_are_random_and_peppered() {
        let first = generate_refresh_token();
        let second = generate_refresh_token();
        assert_ne!(first, second);
        assert_eq!(first.len(), 64);
        assert_ne!(
            hash_refresh_token("pepper-a-123456", &first),
            hash_refresh_token("pepper-b-123456", &first)
        );
        assert_eq!(
            hash_refresh_token("pepper-a-123456", &first),
            hash_refresh_token("pepper-a-123456", &first)
        );
    }

    #[test]
    fn one_time_codes_are_random_and_purpose_bound() {
        let code = generate_one_time_code();
        assert_ne!(code, generate_one_time_code());
        assert_eq!(code.len(), 64);
        // The same plain value hashes differently per purpose and never
        // collides with a refresh-token hash, so codes cannot cross flows.
        assert_ne!(
            hash_one_time_code("pepper-a-123456", "invite", &code),
            hash_one_time_code("pepper-a-123456", "password-reset", &code)
        );
        assert_ne!(
            hash_one_time_code("pepper-a-123456", "invite", &code),
            hash_refresh_token("pepper-a-123456", &code)
        );
    }
}
