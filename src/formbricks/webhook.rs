use anyhow::{bail, Result};
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Verifies a Formbricks webhook signature using the Standard Webhooks spec.
///
/// Headers required:
///   webhook-id        — unique message UUID
///   webhook-timestamp — Unix timestamp in seconds
///   webhook-signature — "v1,<base64-signature>"
///
/// Secret format: "whsec_<base64-encoded-key>"
pub fn verify_signature(
    secret: &str,
    webhook_id: &str,
    webhook_timestamp: &str,
    raw_body: &[u8],
    signature_header: &str,
) -> Result<()> {
    // Decode the signing key.
    let key_b64 = secret
        .strip_prefix("whsec_")
        .ok_or_else(|| anyhow::anyhow!("webhook secret must start with 'whsec_'"))?;
    let key = base64::engine::general_purpose::STANDARD.decode(key_b64)?;

    // Build the signed content string.
    let body_str = std::str::from_utf8(raw_body)?;
    let signed_content = format!("{webhook_id}.{webhook_timestamp}.{body_str}");

    // Compute HMAC-SHA256.
    let mut mac = HmacSha256::new_from_slice(&key)?;
    mac.update(signed_content.as_bytes());
    let computed = mac.finalize().into_bytes();
    let computed_b64 = base64::engine::general_purpose::STANDARD.encode(computed);

    // Parse each signature from the header ("v1,<sig1> v1,<sig2>").
    let valid = signature_header
        .split_whitespace()
        .filter_map(|part| part.strip_prefix("v1,"))
        .any(|sig| constant_time_eq(sig.as_bytes(), computed_b64.as_bytes()));

    if !valid {
        bail!("webhook signature verification failed");
    }
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;

    /// Build a valid (secret, signature_header) pair for the given inputs.
    fn make_signature(key_bytes: &[u8], id: &str, timestamp: &str, body: &[u8]) -> (String, String) {
        let secret = format!("whsec_{}", STANDARD.encode(key_bytes));
        let signed = format!("{id}.{timestamp}.{}", std::str::from_utf8(body).unwrap());
        let mut mac = HmacSha256::new_from_slice(key_bytes).unwrap();
        mac.update(signed.as_bytes());
        let sig = STANDARD.encode(mac.finalize().into_bytes());
        (secret, format!("v1,{sig}"))
    }

    const ID: &str = "msg_01h2xcejqtf2nbrexx3vqjfp0";
    const TIMESTAMP: &str = "1686942000";
    const BODY: &[u8] = b"{\"event\":\"responseFinished\"}";
    const KEY: &[u8] = b"super-secret-key-32-bytes-here!!";

    #[test]
    fn valid_signature_accepted() {
        let (secret, header) = make_signature(KEY, ID, TIMESTAMP, BODY);
        assert!(verify_signature(&secret, ID, TIMESTAMP, BODY, &header).is_ok());
    }

    #[test]
    fn tampered_body_rejected() {
        let (secret, header) = make_signature(KEY, ID, TIMESTAMP, BODY);
        let bad_body = b"{\"event\":\"responseCreated\"}";
        assert!(verify_signature(&secret, ID, TIMESTAMP, bad_body, &header).is_err());
    }

    #[test]
    fn wrong_secret_rejected() {
        let (_, header) = make_signature(KEY, ID, TIMESTAMP, BODY);
        let wrong_secret = format!("whsec_{}", STANDARD.encode(b"wrong-key-32-bytes-here!!!!!!!!!"));
        assert!(verify_signature(&wrong_secret, ID, TIMESTAMP, BODY, &header).is_err());
    }

    #[test]
    fn missing_whsec_prefix_rejected() {
        let raw_b64 = STANDARD.encode(KEY);
        assert!(verify_signature(&raw_b64, ID, TIMESTAMP, BODY, "v1,anything").is_err());
    }

    #[test]
    fn multiple_signatures_in_header_valid_one_passes() {
        let (secret, good_sig) = make_signature(KEY, ID, TIMESTAMP, BODY);
        // Formbricks may send multiple space-separated signatures during rotation.
        let header = format!("v1,invalidsignatureXXXX {good_sig}");
        assert!(verify_signature(&secret, ID, TIMESTAMP, BODY, &header).is_ok());
    }
}
