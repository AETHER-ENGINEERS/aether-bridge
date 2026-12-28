//! Verifying a Bedrock Login (docs/DESIGN.md §2): who the player really is, signed by Xbox Live.
//!
//! The Login packet's connection request is `i32 LE length | JSON | i32 LE length | client data JWT`.
//! The JSON holds `AuthenticationType`, `Certificate` (a JSON string with the legacy `chain`) and
//! `Token`, the multiplayer token. Two ways to a verified identity:
//!
//! - **Multiplayer token** (current clients): an RS256 JWT from Minecraft's authorization service.
//!   Issuer `https://authorization.franchise.minecraft-services.net` (from Minecraft's service
//!   discovery), audience `api://auth-minecraft-services/multiplayer`, keys from the issuer's
//!   OpenID configuration (`jwks_uri`). Claims: `xid` (XUID), `xname` (name), `cpk` (the client's
//!   P-384 key, base64 DER).
//! - **Legacy chain**: three ES384 JWTs. The first is signed by the key in its `x5u` header and names
//!   the next key in `identityPublicKey`; the chain counts as Xbox Live only if that next key is
//!   Mojang's root key. The last holds `extraData.XUID` and `extraData.displayName`.
//!
//! Either way the client data JWT must be signed (ES384) by the client's key. Facts from Minecraft's
//! services and from the format as other servers read it (gophertunnel, MIT: knowledge only).

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p384::ecdsa::signature::Verifier as _;
use p384::pkcs8::DecodePublicKey;
use serde_json::Value;
use std::collections::HashMap;

pub const ISSUER: &str = "https://authorization.franchise.minecraft-services.net";
pub const AUDIENCE: &str = "api://auth-minecraft-services/multiplayer";
/// Mojang's root key for the legacy chain (P-384, base64 DER).
pub const MOJANG_ROOT_KEY: &str = "MHYwEAYHKoZIzj0CAQYFK4EEACIDYgAECRXueJeTDqNRRgJi/vlRufByu/2G0i2Ebt6YMar5QX/R0DIIyrJMcUpruK4QveTfJSTp3Shlq4Gk34cD/4GUWwkv0DVuzeuB+tXija7HBxii03NHDbPAD0AKnLr2wdAp";
/// Allowed clock difference.
const LEEWAY: u64 = 60;

#[derive(Debug)]
pub enum LoginError {
    Malformed(&'static str),
    BadSignature(&'static str),
    Expired,
    WrongIssuer,
    WrongAudience,
    UnknownKey(String),
    NotXboxLive,
}

#[derive(Debug, Clone)]
pub struct Identity {
    pub xuid: u64,
    pub name: String,
    /// "multiplayer token" or "legacy chain".
    pub via: &'static str,
}

/// The issuer's signing keys (RS256), by key ID.
pub struct Jwks {
    keys: HashMap<String, rsa::RsaPublicKey>,
}

impl Jwks {
    pub fn from_json(text: &str) -> Result<Jwks, LoginError> {
        let v: Value = serde_json::from_str(text).map_err(|_| LoginError::Malformed("jwks json"))?;
        let mut keys = HashMap::new();
        for k in v["keys"].as_array().into_iter().flatten() {
            if k["kty"] != "RSA" {
                continue;
            }
            let (Some(kid), Some(n), Some(e)) = (k["kid"].as_str(), k["n"].as_str(), k["e"].as_str()) else { continue };
            let (Ok(n), Ok(e)) = (URL_SAFE_NO_PAD.decode(n), URL_SAFE_NO_PAD.decode(e)) else { continue };
            if let Ok(key) = rsa::RsaPublicKey::new(rsa::BigUint::from_bytes_be(&n), rsa::BigUint::from_bytes_be(&e)) {
                keys.insert(kid.to_string(), key);
            }
        }
        Ok(Jwks { keys })
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

struct Jwt<'a> {
    header: Value,
    claims: Value,
    signed: &'a str,
    sig: Vec<u8>,
}

fn parse_jwt(t: &str) -> Result<Jwt<'_>, LoginError> {
    let mut parts = t.splitn(3, '.');
    let (h, c, s) = (parts.next(), parts.next(), parts.next());
    let (Some(h), Some(c), Some(s)) = (h, c, s) else { return Err(LoginError::Malformed("jwt parts")) };
    let dec = |x: &str| URL_SAFE_NO_PAD.decode(x.trim_end_matches('=')).map_err(|_| LoginError::Malformed("jwt base64"));
    let header = serde_json::from_slice(&dec(h)?).map_err(|_| LoginError::Malformed("jwt header"))?;
    let claims = serde_json::from_slice(&dec(c)?).map_err(|_| LoginError::Malformed("jwt claims"))?;
    Ok(Jwt { header, claims, signed: &t[..h.len() + 1 + c.len()], sig: dec(s)? })
}

fn p384_key(b64_der: &str) -> Result<p384::ecdsa::VerifyingKey, LoginError> {
    let der = STANDARD.decode(b64_der).map_err(|_| LoginError::Malformed("key base64"))?;
    p384::PublicKey::from_public_key_der(&der).map(Into::into).map_err(|_| LoginError::Malformed("key der"))
}

fn check_es384(j: &Jwt, key: &p384::ecdsa::VerifyingKey, what: &'static str) -> Result<(), LoginError> {
    let sig = p384::ecdsa::Signature::from_slice(&j.sig).map_err(|_| LoginError::BadSignature(what))?;
    key.verify(j.signed.as_bytes(), &sig).map_err(|_| LoginError::BadSignature(what))
}

fn check_time(c: &Value, now: u64) -> Result<(), LoginError> {
    if let Some(exp) = c["exp"].as_u64() {
        if now > exp + LEEWAY {
            return Err(LoginError::Expired);
        }
    }
    if let Some(nbf) = c["nbf"].as_u64() {
        if nbf > now + LEEWAY {
            return Err(LoginError::Expired);
        }
    }
    Ok(())
}

/// Split the connection request into its JSON and the client data JWT.
fn split_request(req: &[u8]) -> Result<(Value, String), LoginError> {
    let len = |at: usize| -> Result<usize, LoginError> {
        let b = req.get(at..at + 4).ok_or(LoginError::Malformed("length"))?;
        let n = i32::from_le_bytes(b.try_into().unwrap());
        if n < 0 { Err(LoginError::Malformed("length")) } else { Ok(n as usize) }
    };
    let n = len(0)?;
    let json = req.get(4..4 + n).ok_or(LoginError::Malformed("request json"))?;
    let m = len(4 + n)?;
    let client = req.get(8 + n..8 + n + m).ok_or(LoginError::Malformed("client data"))?;
    let v = serde_json::from_slice(json).map_err(|_| LoginError::Malformed("request json"))?;
    Ok((v, String::from_utf8_lossy(client).into_owned()))
}

/// Verify the connection request. `jwks` is the issuer's key set (None: only the legacy chain can
/// pass). `now` is Unix seconds.
pub fn verify(connection_request: &[u8], jwks: Option<&Jwks>, now: u64) -> Result<Identity, LoginError> {
    let (req, client_data) = split_request(connection_request)?;
    let token = req["Token"].as_str().unwrap_or("");
    let (identity, client_key) = if !token.is_empty() && jwks.is_some() {
        let j = parse_jwt(token)?;
        if j.header["alg"] != "RS256" {
            return Err(LoginError::BadSignature("token alg"));
        }
        let kid = j.header["kid"].as_str().unwrap_or("").to_string();
        let key = jwks.unwrap().keys.get(&kid).ok_or(LoginError::UnknownKey(kid))?;
        let vk = rsa::pkcs1v15::VerifyingKey::<sha2::Sha256>::new(key.clone());
        let sig = rsa::pkcs1v15::Signature::try_from(j.sig.as_slice()).map_err(|_| LoginError::BadSignature("token"))?;
        rsa::signature::Verifier::verify(&vk, j.signed.as_bytes(), &sig).map_err(|_| LoginError::BadSignature("token"))?;
        check_time(&j.claims, now)?;
        if j.claims["iss"].as_str().map(|s| s.trim_end_matches('/')) != Some(ISSUER) {
            return Err(LoginError::WrongIssuer);
        }
        let aud_ok = match &j.claims["aud"] {
            Value::String(a) => a == AUDIENCE,
            Value::Array(a) => a.iter().any(|x| x == AUDIENCE),
            _ => false,
        };
        if !aud_ok {
            return Err(LoginError::WrongAudience);
        }
        let xuid = j.claims["xid"].as_str().and_then(|s| s.parse().ok()).ok_or(LoginError::NotXboxLive)?;
        let name = j.claims["xname"].as_str().unwrap_or("").to_string();
        let cpk = p384_key(j.claims["cpk"].as_str().ok_or(LoginError::Malformed("cpk"))?)?;
        (Identity { xuid, name, via: "multiplayer token" }, cpk)
    } else {
        legacy_chain(&req, now)?
    };
    let cd = parse_jwt(&client_data)?;
    check_es384(&cd, &client_key, "client data")?;
    Ok(identity)
}

fn legacy_chain(req: &Value, now: u64) -> Result<(Identity, p384::ecdsa::VerifyingKey), LoginError> {
    let cert: Value = match &req["Certificate"] {
        Value::String(s) => serde_json::from_str(s).map_err(|_| LoginError::Malformed("certificate"))?,
        _ => req.clone(),
    };
    let chain: Vec<&str> = cert["chain"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if chain.len() != 3 {
        return Err(LoginError::NotXboxLive);
    }
    let first = parse_jwt(chain[0])?;
    let mut key = p384_key(first.header["x5u"].as_str().ok_or(LoginError::Malformed("x5u"))?)?;
    let mojang = p384_key(MOJANG_ROOT_KEY)?;
    let mut rooted = false;
    let mut last = Value::Null;
    for (i, t) in chain.iter().enumerate() {
        let j = parse_jwt(t)?;
        check_es384(&j, &key, "chain")?;
        check_time(&j.claims, now)?;
        if i > 0 && j.claims["iss"] != "Mojang" {
            return Err(LoginError::WrongIssuer);
        }
        if let Some(next) = j.claims["identityPublicKey"].as_str() {
            key = p384_key(next)?;
        }
        if i == 0 {
            rooted = key == mojang;
        }
        last = j.claims;
    }
    if !rooted {
        return Err(LoginError::NotXboxLive);
    }
    let xuid = last.pointer("/extraData/XUID").and_then(Value::as_str).and_then(|s| s.parse().ok()).ok_or(LoginError::NotXboxLive)?;
    let name = last.pointer("/extraData/displayName").and_then(Value::as_str).unwrap_or("").to_string();
    Ok((Identity { xuid, name, via: "legacy chain" }, key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use p384::ecdsa::SigningKey;
    use p384::ecdsa::signature::Signer;
    use p384::pkcs8::EncodePublicKey;
    use rsa::pkcs1v15::SigningKey as RsaSigningKey;
    use rsa::signature::SignatureEncoding;

    fn b64u(b: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(b)
    }

    fn es384(key: &SigningKey, header: Value, claims: Value) -> String {
        let signed = format!("{}.{}", b64u(header.to_string().as_bytes()), b64u(claims.to_string().as_bytes()));
        let sig: p384::ecdsa::Signature = key.sign(signed.as_bytes());
        format!("{signed}.{}", b64u(&sig.to_bytes()))
    }

    fn request(token: &str, client: &str) -> Vec<u8> {
        let json = serde_json::json!({"AuthenticationType": 0, "Certificate": "{\"chain\":[]}", "Token": token}).to_string();
        let mut out = (json.len() as i32).to_le_bytes().to_vec();
        out.extend(json.as_bytes());
        out.extend((client.len() as i32).to_le_bytes());
        out.extend(client.as_bytes());
        out
    }

    #[test]
    fn multiplayer_token_round_trip() {
        let mut rng = rand::thread_rng();
        let rsa_key = rsa::RsaPrivateKey::new(&mut rng, 2048).unwrap();
        let pubk = rsa_key.to_public_key();
        let jwks = Jwks { keys: HashMap::from([("k1".to_string(), pubk)]) };
        let client = SigningKey::random(&mut rng);
        let cpk = STANDARD.encode(client.verifying_key().to_public_key_der().unwrap().as_bytes());
        let claims = serde_json::json!({"iss": ISSUER, "aud": AUDIENCE, "exp": 2_000, "nbf": 900, "xid": "2535400000000001", "xname": "Steve", "cpk": cpk});
        let signed = format!("{}.{}", b64u(br#"{"alg":"RS256","kid":"k1"}"#), b64u(claims.to_string().as_bytes()));
        let sig = RsaSigningKey::<sha2::Sha256>::new(rsa_key).sign(signed.as_bytes()).to_vec();
        let token = format!("{signed}.{}", b64u(&sig));
        let cd = es384(&client, serde_json::json!({"alg": "ES384"}), serde_json::json!({"SkinId": "x"}));
        let id = verify(&request(&token, &cd), Some(&jwks), 1_000).unwrap();
        assert_eq!((id.xuid, id.name.as_str()), (2535400000000001, "Steve"));

        // Client data signed by someone else fails.
        let other = SigningKey::random(&mut rng);
        let bad = es384(&other, serde_json::json!({"alg": "ES384"}), serde_json::json!({}));
        assert!(matches!(verify(&request(&token, &bad), Some(&jwks), 1_000), Err(LoginError::BadSignature(_))));
        // Expired.
        assert!(matches!(verify(&request(&token, &cd), Some(&jwks), 3_000), Err(LoginError::Expired)));
        // A tampered claim breaks the signature.
        let forged = token.replacen(&b64u(claims.to_string().as_bytes()), &b64u(claims.to_string().replace("Steve", "Alex").as_bytes()), 1);
        assert!(matches!(verify(&request(&forged, &cd), Some(&jwks), 1_000), Err(LoginError::BadSignature(_))));
    }

    #[test]
    fn self_signed_chain_is_not_xbox_live() {
        let r = request("", "a.b.c");
        assert!(matches!(verify(&r, None, 0), Err(LoginError::NotXboxLive)));
    }

    #[test]
    fn mojang_root_key_parses() {
        p384_key(MOJANG_ROOT_KEY).unwrap();
    }
}
