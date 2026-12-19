//! Time-based one-time passwords (TOTP, RFC 6238) for two-factor
//! authentication (security rules, section 3.3: TOTP is the preferred
//! second factor).
//!
//! Codes are the interoperable authenticator-app profile: HMAC-SHA1,
//! 6 digits, 30-second period, secret shared as base32 in an
//! `otpauth://` URI. Unlike one-time codes, a TOTP secret must be
//! recoverable to verify future codes, so it is never stored in plain
//! text: it is encrypted with AES-256-GCM under the server-side
//! `TOTP_ENCRYPTION_KEY`, with the owning user id as additional
//! authenticated data so a ciphertext copied to another account cannot
//! be decrypted there. Plain secrets and codes are never logged or
//! audit-logged; the secret leaves the server exactly once, in the
//! setup response to its authenticated owner.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use hmac::{Hmac, Mac};
use sha1::Sha1;

/// Digits in one TOTP code (authenticator-app standard).
pub const TOTP_DIGITS: u32 = 6;
/// Seconds one TOTP code stays current.
pub const TOTP_PERIOD_SECONDS: u64 = 30;
/// Secret length in bytes (160 bits, the RFC 4226 recommendation).
const SECRET_BYTES: usize = 20;
/// AES-GCM nonce length in bytes.
const NONCE_BYTES: usize = 12;
/// Issuer shown in authenticator apps.
const ISSUER: &str = "LMS Center Platform";

/// Generates a fresh random TOTP secret.
pub fn generate_secret() -> [u8; SECRET_BYTES] {
    let mut secret = [0u8; SECRET_BYTES];
    rand::fill(&mut secret);
    secret
}

/// Encodes bytes as RFC 4648 base32 without padding, the form
/// authenticator apps expect in the `secret` parameter.
pub fn base32_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(5) * 8);
    for chunk in bytes.chunks(5) {
        let mut buffer = [0u8; 5];
        buffer[..chunk.len()].copy_from_slice(chunk);
        let value = u64::from_be_bytes([
            0, 0, 0, buffer[0], buffer[1], buffer[2], buffer[3], buffer[4],
        ]);
        // Each input byte yields ceil(8/5) symbols; a partial chunk is
        // zero-padded on the right and emits only its real symbols.
        let symbols = (chunk.len() * 8).div_ceil(5);
        for index in 0..symbols {
            let shift = 35 - 5 * index;
            encoded.push(char::from(
                ALPHABET[usize::try_from((value >> shift) & 0x1f).unwrap_or(0)],
            ));
        }
    }
    encoded
}

/// Percent-encodes a URI component, keeping only RFC 3986 unreserved
/// characters, so an email or issuer with spaces or symbols cannot
/// break out of its `otpauth://` label/parameter slot.
fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(char::from(byte));
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

/// Builds the `otpauth://` provisioning URI the owner scans or pastes
/// into an authenticator app. Returned exactly once, at setup.
pub fn otpauth_uri(email: &str, secret: &[u8]) -> String {
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={}&period={}",
        percent_encode(ISSUER),
        percent_encode(email),
        base32_encode(secret),
        percent_encode(ISSUER),
        TOTP_DIGITS,
        TOTP_PERIOD_SECONDS,
    )
}

/// The 6-digit code for one counter value (RFC 4226 dynamic truncation
/// of HMAC-SHA1 over the big-endian counter).
fn code_at(secret: &[u8], counter: u64) -> String {
    let mut mac =
        <Hmac<Sha1> as hmac::KeyInit>::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 0x0f);
    let binary = (u32::from(digest[offset]) & 0x7f) << 24
        | u32::from(digest[offset + 1]) << 16
        | u32::from(digest[offset + 2]) << 8
        | u32::from(digest[offset + 3]);
    format!("{:06}", binary % 10u32.pow(TOTP_DIGITS))
}

/// Verifies a submitted code at `now_seconds`, accepting the previous,
/// current and next period to tolerate authenticator clock drift.
/// Returns the matched counter so the caller can persist it and refuse
/// any code at or before it again (replay protection inside the drift
/// window). Comparison is constant-time per candidate and every
/// candidate is checked, so timing reveals neither the matching period
/// nor how much of the code was correct.
pub fn verify_code(
    secret: &[u8],
    code: &str,
    now_seconds: u64,
    last_used_counter: Option<i64>,
) -> Option<i64> {
    if code.len() != usize::try_from(TOTP_DIGITS).unwrap_or(usize::MAX)
        || !code.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let current = (now_seconds / TOTP_PERIOD_SECONDS).cast_signed();
    let mut matched = None;
    for counter in [current - 1, current, current + 1] {
        if counter < 0 {
            continue;
        }
        let expected = code_at(secret, counter.cast_unsigned());
        if super::token::constant_time_eq(&expected, code)
            && last_used_counter.is_none_or(|last| counter > last)
        {
            matched = Some(counter);
        }
    }
    matched
}

/// Current Unix time in seconds for code verification.
pub fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn parse_encryption_key(key_hex: &str) -> Result<[u8; 32], String> {
    let bytes =
        hex_decode(key_hex).ok_or_else(|| "TOTP_ENCRYPTION_KEY is not valid hex".to_string())?;
    bytes
        .try_into()
        .map_err(|_| "TOTP_ENCRYPTION_KEY must decode to 32 bytes".to_string())
}

/// Encrypts a TOTP secret for storage: hex of `nonce || ciphertext`,
/// AES-256-GCM under `TOTP_ENCRYPTION_KEY`, bound to `user_id` as
/// additional authenticated data.
pub fn encrypt_secret(key_hex: &str, user_id: &str, secret: &[u8]) -> Result<String, String> {
    let key = parse_encryption_key(key_hex)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|error| error.to_string())?;
    let nonce: [u8; NONCE_BYTES] = rand::random();
    let ciphertext = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: secret,
                aad: user_id.as_bytes(),
            },
        )
        .map_err(|_| "cannot encrypt TOTP secret".to_string())?;
    let mut stored = nonce.to_vec();
    stored.extend_from_slice(&ciphertext);
    Ok(hex_encode(&stored))
}

/// Decrypts a stored TOTP secret. Any tampering, wrong key or wrong
/// owning user fails authentication and returns an error; callers map
/// it to the generic two-factor failure, never to a distinct response.
pub fn decrypt_secret(key_hex: &str, user_id: &str, stored_hex: &str) -> Result<Vec<u8>, String> {
    let key = parse_encryption_key(key_hex)?;
    let stored =
        hex_decode(stored_hex).ok_or_else(|| "stored TOTP secret is malformed".to_string())?;
    if stored.len() <= NONCE_BYTES {
        return Err("stored TOTP secret is malformed".to_string());
    }
    let (nonce, ciphertext) = stored.split_at(NONCE_BYTES);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|error| error.to_string())?;
    cipher
        .decrypt(
            &Nonce::try_from(nonce).expect("stored nonce is exactly 12 bytes"),
            Payload {
                msg: ciphertext,
                aad: user_id.as_bytes(),
            },
        )
        .map_err(|_| "cannot decrypt TOTP secret".to_string())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

fn hex_decode(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 Appendix B test secret (ASCII "12345678901234567890").
    fn rfc_secret() -> Vec<u8> {
        // RFC 6238 Appendix B secret: the digits 1-9 then 0, twice.
        (0..20).map(|index| b'0' + ((index + 1) % 10)).collect()
    }
    fn random_key_hex() -> String {
        hex_encode(&rand::random::<[u8; 32]>())
    }

    #[test]
    fn rfc6238_sha1_test_vectors() {
        // RFC 6238 vectors are 8 digits; the 6-digit code is their tail.
        for (now, expected) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(
                verify_code(&rfc_secret(), expected, now, None),
                Some((now / TOTP_PERIOD_SECONDS).cast_signed()),
                "now={now}"
            );
        }
    }

    #[test]
    fn base32_matches_rfc4648_vectors() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "MY"),
            ("fo", "MZXQ"),
            ("foo", "MZXW6"),
            ("foob", "MZXW6YQ"),
            ("fooba", "MZXW6YTB"),
            ("foobar", "MZXW6YTBOI"),
        ] {
            assert_eq!(base32_encode(plain.as_bytes()), encoded);
        }
        assert_eq!(
            base32_encode(&rfc_secret()),
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
        );
    }

    #[test]
    fn otpauth_uri_is_encoded_and_complete() {
        let uri = otpauth_uri("user+test@example.com", &rfc_secret());
        assert_eq!(
            uri,
            "otpauth://totp/LMS%20Center%20Platform:user%2Btest%40example.com\
             ?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ\
             &issuer=LMS%20Center%20Platform&algorithm=SHA1&digits=6&period=30"
        );
    }

    #[test]
    fn drift_window_and_replay_protection() {
        let now = 1_234_567_890;
        let current = (now / TOTP_PERIOD_SECONDS).cast_signed();
        let previous_code = code_at(&rfc_secret(), (current - 1).cast_unsigned());
        let current_code = code_at(&rfc_secret(), current.cast_unsigned());
        let stale_code = code_at(&rfc_secret(), (current - 2).cast_unsigned());
        assert_eq!(
            verify_code(&rfc_secret(), &previous_code, now, None),
            Some(current - 1)
        );
        assert_eq!(
            verify_code(&rfc_secret(), &current_code, now, None),
            Some(current)
        );
        assert_eq!(verify_code(&rfc_secret(), &stale_code, now, None), None);
        // A code already consumed (counter persisted) never verifies
        // again, even inside the drift window.
        assert_eq!(
            verify_code(&rfc_secret(), &current_code, now, Some(current)),
            None
        );
        assert_eq!(
            verify_code(&rfc_secret(), &previous_code, now, Some(current)),
            None
        );
    }

    #[test]
    fn malformed_codes_never_verify() {
        for code in ["", "12345", "1234567", "12a456", " 12345"] {
            assert_eq!(verify_code(&rfc_secret(), code, 59, None), None, "{code:?}");
        }
    }

    #[test]
    fn secret_encryption_round_trips_and_binds_to_user() {
        let key_hex = random_key_hex();
        let secret = generate_secret();
        let stored = encrypt_secret(&key_hex, "user-1", &secret).unwrap();
        assert_ne!(stored, hex_encode(&secret));
        assert_eq!(decrypt_secret(&key_hex, "user-1", &stored).unwrap(), secret);
        // Same secret encrypts differently every time (random nonce).
        assert_ne!(stored, encrypt_secret(&key_hex, "user-1", &secret).unwrap());
        // A ciphertext moved to another account, or read with another
        // key, or tampered with, fails authentication.
        assert!(decrypt_secret(&key_hex, "user-2", &stored).is_err());
        let other_key = random_key_hex();
        assert!(decrypt_secret(&other_key, "user-1", &stored).is_err());
        let mut tampered = stored.clone();
        tampered.replace_range(30..32, "00");
        if tampered == stored {
            tampered.replace_range(30..32, "ff");
        }
        assert!(decrypt_secret(&key_hex, "user-1", &tampered).is_err());
        assert!(decrypt_secret(&key_hex, "user-1", "not-hex").is_err());
        assert!(encrypt_secret("abcd", "user-1", &secret).is_err());
    }
}
