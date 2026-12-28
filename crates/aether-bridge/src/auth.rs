//! Fetching the keys that sign Bedrock multiplayer tokens: Minecraft's service discovery names the
//! issuer, the issuer's OpenID configuration names its key set. Fetched at start and again when a
//! login names a key we don't have.

use ab_bedrock::login::{Identity, Jwks, LoginError};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

const DISCOVERY: &str = "https://client.discovery.minecraft-services.net/api/v1.0/discovery/MinecraftPE/builds/";

pub struct Keys {
    jwks: RwLock<Option<(Arc<Jwks>, Instant)>>,
    /// The operator chose to let unverified logins in (AB_ALLOW_UNVERIFIED=1).
    pub allow_unverified: bool,
}

fn get(url: &str) -> Result<String, String> {
    ureq::get(url).timeout(Duration::from_secs(15)).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())
}

fn fetch() -> Result<Jwks, String> {
    let disc: serde_json::Value = serde_json::from_str(&get(&format!("{DISCOVERY}{}", crate::GAME_VERSION))?).map_err(|e| e.to_string())?;
    let issuer = disc
        .pointer("/result/serviceEnvironments/auth/prod/issuer")
        .and_then(|v| v.as_str())
        .ok_or("discovery has no auth issuer")?
        .trim_end_matches('/')
        .to_string();
    if issuer != ab_bedrock::login::ISSUER {
        return Err(format!("discovery names an issuer we don't know: {issuer}"));
    }
    let conf: serde_json::Value =
        serde_json::from_str(&get(&format!("{issuer}/.well-known/openid-configuration"))?).map_err(|e| e.to_string())?;
    let jwks_uri = conf["jwks_uri"].as_str().ok_or("no jwks_uri")?;
    Jwks::from_json(&get(jwks_uri)?).map_err(|e| format!("{e:?}"))
}

impl Keys {
    pub fn load() -> Keys {
        let allow_unverified = std::env::var("AB_ALLOW_UNVERIFIED").map(|v| v == "1").unwrap_or(false);
        let k = Keys { jwks: RwLock::new(None), allow_unverified };
        k.refresh();
        k
    }

    fn refresh(&self) {
        match fetch() {
            Ok(j) => {
                eprintln!("Xbox Live login keys: {} from Minecraft's authorization service.", j.len());
                *self.jwks.write().unwrap() = Some((Arc::new(j), Instant::now()));
            }
            Err(e) => eprintln!("Can't fetch Minecraft's login keys ({e}); multiplayer tokens can't be verified until it works."),
        }
    }

    /// Verify a Login's connection request.
    pub fn verify(&self, request: &[u8]) -> Result<Identity, LoginError> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let current = self.jwks.read().unwrap().clone();
        let r = ab_bedrock::login::verify(request, current.as_ref().map(|c| &*c.0), now);
        if let Err(LoginError::UnknownKey(_)) = &r {
            let stale = current.map(|c| c.1.elapsed() > Duration::from_secs(60)).unwrap_or(true);
            if stale {
                self.refresh();
                let again = self.jwks.read().unwrap().clone();
                return ab_bedrock::login::verify(request, again.as_ref().map(|c| &*c.0), now);
            }
        }
        r
    }
}
