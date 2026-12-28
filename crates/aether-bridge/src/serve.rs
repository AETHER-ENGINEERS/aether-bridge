//! `aether-bridge serve`: show up in Bedrock's LAN list and let clients join (Phase 1).
//!
//! LAN discovery and signalling both run on UDP 7551. A client broadcasts a request, we answer
//! with our world card under our network ID, and it sends its SDP offer to that ID. From 26.70
//! (discovery version 1) clients send signals as reliable packets: we acknowledge each one and
//! send ours the same way, repeating until acknowledged.

use crate::session;
use ab_nethernet::discovery::{Body, Packet, ServerData};
use ab_nethernet::signal::{Kind, Signal};
use socket2::{Domain, Socket, Type};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Config {
    pub server_name: String,
    pub level_name: String,
    pub max_players: i32,
}

/// Waits before each repeat of an unacknowledged reliable signal.
const RESEND: [u64; 7] = [100, 200, 400, 500, 500, 500, 500];

struct Pending {
    to: SocketAddr,
    bytes: Vec<u8>,
    tries: usize,
    next: Instant,
}

fn bind_discovery() -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
    s.set_reuse_address(true)?;
    s.set_broadcast(true)?;
    s.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), ab_nethernet::LAN_DISCOVERY_PORT).into())?;
    Ok(s.into())
}

/// The local address the OS would use to reach `peer` (no packet is sent).
fn local_ip_toward(peer: IpAddr) -> IpAddr {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect(SocketAddr::new(peer, 9))?;
            s.local_addr()
        })
        .map(|a| a.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

/// Bridge mode when `AB_JAVA_SERVER` is set: the companion's folder (`AB_COMPANION_DIR`, holding
/// `secret.txt` and `export/`), Mojang's Java packet report (`AB_JAVA_REPORTS`, the `packets.json`)
/// and Mojang's Bedrock block metadata (`AB_BEDROCK_BLOCKS`, the `mojang-blocks.json`).
fn load_bridge() -> Option<Arc<crate::relay::Bridge>> {
    let server = std::env::var("AB_JAVA_SERVER").ok()?;
    let need = |k: &str| {
        std::env::var(k).unwrap_or_else(|_| {
            eprintln!("Bridge mode needs {k} too (see the README).");
            std::process::exit(2)
        })
    };
    let dir = std::path::PathBuf::from(need("AB_COMPANION_DIR"));
    let secret_hex = std::fs::read_to_string(dir.join("secret.txt")).unwrap_or_else(|e| {
        eprintln!("Can't read the companion's secret.txt: {e}");
        std::process::exit(2)
    });
    let secret = ab_bedrock::schema::unhex(secret_hex.trim()).unwrap_or_else(|_| {
        eprintln!("The companion's secret.txt isn't hex.");
        std::process::exit(2)
    });
    let ids = ab_java::PacketIds::load(need("AB_JAVA_REPORTS")).unwrap_or_else(|e| {
        eprintln!("Can't read the Java packet report: {e}");
        std::process::exit(2)
    });
    let java = crate::java::JavaConfig { server: server.clone(), secret, ids: Arc::new(ids) };
    let b = crate::relay::Bridge::load(java, &dir.join("export"), need("AB_BEDROCK_BLOCKS").as_ref()).unwrap_or_else(|e| {
        eprintln!("Can't load the bridge tables: {e}");
        std::process::exit(2)
    });
    eprintln!(
        "Bridge mode: Java server {server}; {} block states ({} same name, {} renamed, {} stand-ins).",
        b.blocks.ids.len(),
        b.blocks.exact_name,
        b.blocks.renamed,
        b.blocks.stand_in
    );
    eprintln!(
        "Items: {} Java items, {} same name, {} renamed, {} stand-ins; {} Bedrock items in the registry.",
        b.items.ids.len(),
        b.items.same_name,
        b.items.renamed,
        b.items.stand_in,
        b.items.registry.len()
    );
    eprintln!(
        "Entities: {} Java types shown on Bedrock, {} as stand-ins, {} not yet.",
        b.entities.shown,
        b.entities.stand_ins,
        b.entities.hidden.len()
    );
    Some(Arc::new(b))
}

/// Signalling for consoles joining by address (through a phone app, or from outside the network):
/// HTTP, or HTTPS when `AB_TLS_CERT` and `AB_TLS_KEY` name PEM files, on TCP `AB_SIGNAL_PORT`
/// (default 19132). The answer carries the operator identity, made on first start in
/// `AB_VAULT_DIR` (default `aether-bridge-vault`). `AB_RTC_PORTS` (`first-last`) fixes the UDP
/// ports for the sessions, and `AB_PUBLIC_ADDR` is the host's public IP for players outside.
fn remote_signalling(cfg: &Config, schemas: Arc<ab_bedrock::schema::Schemas>, bridge: Option<Arc<crate::relay::Bridge>>) {
    let port: u16 = std::env::var("AB_SIGNAL_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(19132);
    let vault = std::env::var("AB_VAULT_DIR").unwrap_or_else(|_| "aether-bridge-vault".into());
    let key = match ab_nethernet::identity::OperatorKey::load_or_create(vault.as_ref()) {
        Ok(k) => Arc::new(k),
        Err(e) => {
            eprintln!("Can't set up the operator identity in {vault}: {e}; joining by address is off.");
            return;
        }
    };
    let tls = match (std::env::var("AB_TLS_CERT"), std::env::var("AB_TLS_KEY")) {
        (Ok(c), Ok(k)) => match ab_nethernet::http::tls_config(c.as_ref(), k.as_ref()) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("Can't read the TLS certificate or key ({e}); serving plain HTTP.");
                None
            }
        },
        _ => None,
    };
    let ports = std::env::var("AB_RTC_PORTS").ok().and_then(|r| {
        let (a, b) = r.split_once('-')?;
        Some(a.trim().parse::<u16>().ok()?..=b.trim().parse::<u16>().ok()?)
    });
    let public: Option<IpAddr> = std::env::var("AB_PUBLIC_ADDR").ok().and_then(|a| a.parse().ok());
    let info = serde_json::json!({
        "name": cfg.server_name,
        "protocol": schemas.protocol,
        "version": crate::GAME_VERSION,
        "level": cfg.level_name,
        "players": 0,
        "maxPlayers": cfg.max_players,
        "gameType": 0,
    })
    .to_string();
    let https = tls.is_some();
    let ports_note = ports.as_ref().map(|r| format!(", UDP {}-{}", r.start(), r.end())).unwrap_or_default();
    let handlers = Arc::new(ab_nethernet::http::Handlers {
        info: Box::new(move || info.clone()),
        offer: Box::new(move |from, offer| {
            let local_ip = local_ip_toward(from.ip());
            let (answer, peer) = match ab_nethernet::rtc::accept_with(offer, local_ip, ports.clone(), public.map(|ip| SocketAddr::new(ip, 0))) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("{from}: can't accept a remote offer: {e:?}");
                    return None;
                }
            };
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let answer = ab_nethernet::identity::with_identity(&answer, &key, now);
            eprintln!("{from}: join by address, answering.");
            let (schemas, bridge) = (schemas.clone(), bridge.clone());
            std::thread::spawn(move || session::run(peer, schemas, from, bridge));
            Some(answer)
        }),
    });
    let fingerprint = ab_nethernet::identity::OperatorKey::load_or_create(vault.as_ref()).map(|k| k.fingerprint()).unwrap_or_default();
    match ab_nethernet::http::serve(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port), tls, handlers) {
        Ok(()) => eprintln!(
            "Joining by address: {} on TCP {port}{}. Operator key fingerprint (players see it once): {fingerprint}",
            if https { "HTTPS" } else { "HTTP" },
            ports_note
        ),
        Err(e) => eprintln!("Can't listen on TCP {port} for joining by address: {e}"),
    }
}

pub fn run(cfg: Config) {
    let schemas = Arc::new(crate::schemas());
    let bridge = load_bridge();
    if !ab_bedrock::KNOWN_PROTOCOLS.contains(&schemas.protocol) {
        eprintln!("Note: the schemas are for protocol {}, which this build hasn't been checked against.", schemas.protocol);
    }
    let sock = bind_discovery().unwrap_or_else(|e| {
        eprintln!("Can't bind UDP {}: {e}", ab_nethernet::LAN_DISCOVERY_PORT);
        std::process::exit(1)
    });
    sock.set_read_timeout(Some(Duration::from_millis(50))).ok();
    let network_id: u64 = rand::random::<u64>() >> 1;
    let card = ServerData {
        server_name: cfg.server_name.clone(),
        protocol: schemas.protocol as i32,
        version: crate::GAME_VERSION.into(),
        level_name: cfg.level_name.clone(),
        players: 0,
        max_players: cfg.max_players,
        game_type: 1,
        editor_world: false,
        hardcore: false,
        accepts_online_auth: true,
        accepts_self_signed_auth: true,
        nonce: String::new(),
        connection_type: 4,
    };
    let card_hex = card.to_hex();
    remote_signalling(&cfg, schemas.clone(), bridge.clone());
    eprintln!("Aether Bridge on the LAN as \"{}\" (network ID {network_id}), UDP {}.", cfg.server_name, ab_nethernet::LAN_DISCOVERY_PORT);

    let mut pending: HashMap<(u64, u64), Pending> = HashMap::new();
    let mut seen: HashMap<(u64, u64, u64), Instant> = HashMap::new();
    let nonce: u64 = rand::random();
    let mut sequence: u64 = 0;
    let mut buf = [0u8; 4096];
    loop {
        // Repeat unacknowledged reliable signals.
        let now = Instant::now();
        pending.retain(|_, p| {
            if now < p.next {
                return true;
            }
            let _ = sock.send_to(&p.bytes, p.to);
            p.tries += 1;
            match RESEND.get(p.tries) {
                Some(ms) => {
                    p.next = now + Duration::from_millis(*ms);
                    true
                }
                None => false,
            }
        });
        seen.retain(|_, t| now.duration_since(*t) < Duration::from_secs(15));

        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let Ok(pk) = Packet::open(&buf[..n]) else { continue };
        if pk.sender == network_id {
            continue; // our own broadcast
        }
        let version = pk.version;
        let (text, reliable) = match pk.body {
            Body::Request => {
                let reply = Packet { sender: network_id, version, body: Body::Response { card_hex: card_hex.clone() } };
                let _ = sock.send_to(&reply.seal(), from);
                continue;
            }
            Body::Ack { nonce: n, sequence: s, recipient } if recipient == network_id => {
                pending.remove(&(n, s));
                continue;
            }
            Body::Message { recipient, data } if recipient == network_id => (data, false),
            Body::Reliable { recipient, nonce: n, sequence: s, data } if recipient == network_id => {
                let ack = Packet { sender: network_id, version, body: Body::Ack { recipient: pk.sender, nonce: n, sequence: s } };
                let _ = sock.send_to(&ack.seal(), from);
                if seen.insert((pk.sender, n, s), now).is_some() {
                    continue; // a repeat
                }
                (data, true)
            }
            _ => continue,
        };
        let Some(sig) = Signal::parse(&text) else { continue };
        if sig.kind != Kind::ConnectRequest {
            continue; // candidates aren't needed: the client runs the checks against ours
        }
        let local_ip = local_ip_toward(from.ip());
        let reply = match ab_nethernet::rtc::accept(&sig.data, local_ip) {
            Ok((answer, peer)) => {
                eprintln!("{from}: join offer, answering ({} bytes).", answer.len());
                let schemas = schemas.clone();
                let client = from;
                let bridge = bridge.clone();
                std::thread::spawn(move || session::run(peer, schemas, client, bridge));
                Signal { kind: Kind::ConnectResponse, connection_id: sig.connection_id, data: answer }
            }
            Err(e) => {
                eprintln!("{from}: can't accept the offer: {e:?}");
                Signal { kind: Kind::ConnectError, connection_id: sig.connection_id, data: "13".into() }
            }
        };
        let text = reply.to_string();
        if reliable {
            sequence += 1;
            let body = Body::Reliable { recipient: pk.sender, nonce, sequence, data: text };
            let bytes = Packet { sender: network_id, version, body }.seal();
            let _ = sock.send_to(&bytes, from);
            pending.insert((nonce, sequence), Pending { to: from, bytes, tries: 0, next: now + Duration::from_millis(RESEND[0]) });
        } else {
            let body = Body::Message { recipient: pk.sender, data: text };
            let _ = sock.send_to(&Packet { sender: network_id, version, body }.seal(), from);
        }
    }
}
