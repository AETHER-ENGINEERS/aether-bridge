//! The server identity in a NetherNet SDP answer (`a=identity`), as Mojang's NetherNet onboarding
//! guide describes it for remote servers: a self-issued JWT carrying the operator's long-lived public
//! key (`cpk`, a P-384 JWK) and signed with it, plus a detached ES384 JWS over the answer's DTLS
//! fingerprints. Clients pin the key on first use over plain HTTP; over HTTPS the certificate is the
//! anchor.
//!
//! The operator key is made on first start and kept in the bridge's own vault folder. Nothing here
//! logs or shows it; only the public key's SHA-256 fingerprint is printed, for players to compare
//! with the trust prompt.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p384::ecdsa::signature::Signer;
use p384::ecdsa::{Signature, SigningKey};
use p384::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;

pub struct OperatorKey {
    key: SigningKey,
}

impl OperatorKey {
    /// Load the key from `vault/operator-key.der`, or make one there.
    pub fn load_or_create(vault: &Path) -> std::io::Result<OperatorKey> {
        std::fs::create_dir_all(vault)?;
        let file = vault.join("operator-key.der");
        if let Ok(der) = std::fs::read(&file) {
            let key = SigningKey::from_pkcs8_der(&der).map_err(|e| std::io::Error::other(format!("operator key: {e}")))?;
            return Ok(OperatorKey { key });
        }
        let key = SigningKey::random(&mut rand_core::OsRng);
        let der = key.to_pkcs8_der().map_err(|e| std::io::Error::other(e.to_string()))?;
        std::fs::write(&file, der.as_bytes())?;
        Ok(OperatorKey { key })
    }

    fn jwk(&self) -> serde_json::Value {
        let point = self.key.verifying_key().to_encoded_point(false);
        json!({
            "kty": "EC",
            "crv": "P-384",
            "x": URL_SAFE_NO_PAD.encode(point.x().unwrap()),
            "y": URL_SAFE_NO_PAD.encode(point.y().unwrap()),
        })
    }

    /// SHA-256 of the public key (uncompressed point), as colon-separated hex: what players can
    /// compare with the console's trust prompt.
    pub fn fingerprint(&self) -> String {
        let point = self.key.verifying_key().to_encoded_point(false);
        Sha256::digest(point.as_bytes()).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
    }

    fn sign(&self, input: &str) -> String {
        let sig: Signature = self.key.sign(input.as_bytes());
        URL_SAFE_NO_PAD.encode(sig.to_bytes())
    }

    /// The `a=identity` value for an answer with these `a=fingerprint` lines.
    pub fn identity(&self, fingerprints: &[(String, String)], now: u64) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES384","typ":"JWT"}"#);
        let claims = json!({"cpk": self.jwk(), "iat": now, "exp": now + 3600, "iss": "Aether Bridge"});
        let claims = URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
        let signed = format!("{header}.{claims}");
        let token = format!("{signed}.{}", self.sign(&signed));

        // Detached JWS over canonical JSON (keys sorted, no whitespace).
        let entries: Vec<String> = fingerprints
            .iter()
            .map(|(alg, digest)| format!(r#"{{"algorithm":"{}","digest":"{}"}}"#, alg.to_lowercase(), digest.to_uppercase()))
            .collect();
        let payload = format!(r#"{{"fingerprint":[{}]}}"#, entries.join(","));
        let jws_header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES384"}"#);
        let input = format!("{jws_header}.{}", URL_SAFE_NO_PAD.encode(payload.as_bytes()));
        let detached = format!("{jws_header}..{}", self.sign(&input));

        let assertion = json!({"token": token, "fingerprints": detached}).to_string();
        let envelope = json!({"idp": {"domain": "aether-bridge", "protocol": "default"}, "assertion": assertion});
        STANDARD.encode(envelope.to_string().as_bytes())
    }
}

/// Put `a=identity` into an SDP answer: at session level, after the fingerprint lines and before
/// the first media section.
pub fn with_identity(answer: &str, key: &OperatorKey, now: u64) -> String {
    let lines: Vec<&str> = answer.split("\r\n").filter(|l| !l.is_empty()).collect();
    let fingerprints: Vec<(String, String)> = lines
        .iter()
        .filter_map(|l| l.strip_prefix("a=fingerprint:"))
        .filter_map(|f| f.split_once(' ').map(|(a, d)| (a.to_string(), d.to_string())))
        .collect();
    let identity = format!("a=identity:{}", key.identity(&fingerprints, now));
    let mut out = Vec::with_capacity(lines.len() + 1);
    let mut placed = false;
    for l in &lines {
        if !placed && l.starts_with("m=") {
            out.push(identity.as_str());
            placed = true;
        }
        out.push(l);
    }
    if !placed {
        out.push(identity.as_str());
    }
    out.join("\r\n") + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_goes_before_the_media_section() {
        let dir = std::env::temp_dir().join(format!("ab-vault-test-{}", std::process::id()));
        let key = OperatorKey::load_or_create(&dir).unwrap();
        let again = OperatorKey::load_or_create(&dir).unwrap();
        assert_eq!(key.fingerprint(), again.fingerprint(), "the key is kept");
        let answer = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\na=fingerprint:sha-256 AA:BB\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:0\r\n";
        let out = with_identity(answer, &key, 1000);
        let i = out.find("a=identity:").unwrap();
        assert!(i < out.find("m=application").unwrap() && i > out.find("a=fingerprint").unwrap());
        let b64 = out[i + 11..].split("\r\n").next().unwrap();
        let env: serde_json::Value = serde_json::from_slice(&STANDARD.decode(b64).unwrap()).unwrap();
        let assertion: serde_json::Value = serde_json::from_str(env["assertion"].as_str().unwrap()).unwrap();
        // The token verifies with its own cpk, and the detached JWS with the same key over the
        // canonical fingerprint list.
        use p384::ecdsa::signature::Verifier;
        let token = assertion["token"].as_str().unwrap();
        let (signed, sig) = token.rsplit_once('.').unwrap();
        let claims: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(signed.split('.').nth(1).unwrap()).unwrap()).unwrap();
        let x = URL_SAFE_NO_PAD.decode(claims["cpk"]["x"].as_str().unwrap()).unwrap();
        let y = URL_SAFE_NO_PAD.decode(claims["cpk"]["y"].as_str().unwrap()).unwrap();
        let point = p384::EncodedPoint::from_affine_coordinates(x.as_slice().into(), y.as_slice().into(), false);
        let vk = p384::ecdsa::VerifyingKey::from_encoded_point(&point).unwrap();
        vk.verify(signed.as_bytes(), &Signature::from_slice(&URL_SAFE_NO_PAD.decode(sig).unwrap()).unwrap()).unwrap();
        let detached = assertion["fingerprints"].as_str().unwrap();
        let (h, s) = detached.split_once("..").unwrap();
        let payload = URL_SAFE_NO_PAD.encode(br#"{"fingerprint":[{"algorithm":"sha-256","digest":"AA:BB"}]}"#);
        vk.verify(format!("{h}.{payload}").as_bytes(), &Signature::from_slice(&URL_SAFE_NO_PAD.decode(s).unwrap()).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
