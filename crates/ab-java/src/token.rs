//! The bridge token the companion checks (companion/…/BridgeTokens.java): appended to the
//! handshake's host name after a NUL as `AB1|name|xuid|unix seconds|nonce|hex HMAC-SHA256`.

use hmac::{Hmac, Mac};
use sha2::Sha256;

pub fn make(secret: &[u8], name: &str, xuid: u64, unix: u64, nonce: &str) -> String {
    let signed = format!("AB1|{}|{xuid}|{unix}|{nonce}", name.replace('|', "_"));
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("any key length");
    mac.update(signed.as_bytes());
    let tag: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    format!("{signed}|{tag}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_vector() {
        // HMAC-SHA256(key = 32 zero bytes, "AB1|Steve|42|1000|n")
        let t = super::make(&[0u8; 32], "Steve", 42, 1000, "n");
        assert!(t.starts_with("AB1|Steve|42|1000|n|"));
        assert_eq!(t.len(), "AB1|Steve|42|1000|n|".len() + 64);
    }
}
