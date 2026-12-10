use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, Rng};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

const PASSWORD_CHARSET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz";

/// Generates an easy-to-read random alphanumeric access password,
/// excluding ambiguous characters (`0`, `O`, `1`, `I`, `l`).
pub fn generate_access_password(len: usize) -> String {
    let mut rng = OsRng;
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        let idx = rng.gen_range(0..PASSWORD_CHARSET.len());
        out.push(PASSWORD_CHARSET[idx] as char);
    }
    out
}

/// Generates a cryptographically random 32-byte challenge nonce.
pub fn generate_nonce() -> [u8; 32] {
    let mut nonce = [0u8; 32];
    OsRng.fill(&mut nonce);
    nonce
}

/// Generates a lowercase hex token of `bytes * 2` hex characters using `OsRng`.
pub fn generate_random_hex_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    OsRng.fill(buf.as_mut_slice());
    let mut out = String::with_capacity(bytes * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Computes `HMAC-SHA256(password.as_bytes(), nonce)` for challenge-response auth.
pub fn compute_auth_response(password: &str, nonce: &[u8; 32]) -> [u8; 32] {
    let mut mac =
        HmacSha256::new_from_slice(password.as_bytes()).expect("HMAC accepts any key length");
    mac.update(nonce);
    let result = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

/// Performs constant-time verification of `response` against `HMAC-SHA256(password, nonce)`.
pub fn verify_auth_response(password: &str, nonce: &[u8; 32], response: &[u8; 32]) -> bool {
    let mut mac =
        HmacSha256::new_from_slice(password.as_bytes()).expect("HMAC accepts any key length");
    mac.update(nonce);
    mac.verify_slice(response).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_excludes_ambiguous_chars() {
        let pw = generate_access_password(64);
        assert_eq!(pw.len(), 64);
        for ch in ['0', 'O', '1', 'I', 'l'] {
            assert!(!pw.contains(ch), "unexpected ambiguous char: {ch}");
        }
    }

    #[test]
    fn hmac_challenge_response_roundtrip() {
        let nonce = generate_nonce();
        let response = compute_auth_response("secret-42", &nonce);
        assert!(verify_auth_response("secret-42", &nonce, &response));
        assert!(!verify_auth_response("wrong-pw", &nonce, &response));

        let mut tampered = response;
        tampered[0] ^= 0xFF;
        assert!(!verify_auth_response("secret-42", &nonce, &tampered));
    }
}
