//! `aether-bridge probe [host]`: play a Bedrock client's part against a NetherNet LAN host (ours
//! or any other) and report each step. The test harness for Phase 1: discovery, signalling,
//! WebRTC, then the join sequence up to PlayerSpawn.

use ab_bedrock::Compression;
use ab_bedrock::batch::{Framing, Packet};
use ab_nethernet::discovery::{self, Body};
use ab_nethernet::signal::{Kind, Signal};
use ab_nethernet::{RELIABLE_CHANNEL, Reassembler, fragment, rtc::FRAGMENT_SIZE};
use serde_json::json;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};
use str0m::change::SdpAnswer;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, RtcConfig};

fn fail(msg: &str) -> ! {
    eprintln!("probe: {msg}");
    std::process::exit(1)
}

/// One HTTP request, plain text: returns (status line, body).
fn http(addr: &str, req: &str) -> Option<(String, String)> {
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect(addr).ok()?;
    c.write_all(req.as_bytes()).ok()?;
    let mut out = String::new();
    c.read_to_string(&mut out).ok()?;
    let (head, body) = out.split_once("\r\n\r\n")?;
    Some((head.lines().next()?.to_string(), body.to_string()))
}

pub fn run(host: Option<String>) {
    let s = crate::schemas();
    let remote = host.as_deref().and_then(|h| h.strip_prefix("http://")).map(|h| h.trim_end_matches('/').to_string());
    let lan_host = if remote.is_some() { "127.0.0.1" } else { host.as_deref().unwrap_or("127.0.0.1") };
    let target: SocketAddr = format!("{}:{}", lan_host, ab_nethernet::LAN_DISCOVERY_PORT)
        .parse()
        .unwrap_or_else(|_| fail("bad host"));
    let disc = UdpSocket::bind("0.0.0.0:0").unwrap();
    disc.set_broadcast(true).ok();
    disc.set_read_timeout(Some(Duration::from_millis(200))).ok();
    let me: u64 = rand::random::<u64>() >> 1;
    let version = discovery::VERSION_26_70;

    let mut buf = [0u8; 4096];
    if let Some(addr) = &remote {
        let (status, body) = http(addr, "GET /v1/join HTTP/1.1\r\nHost: x\r\n\r\n").unwrap_or_else(|| fail("no answer to GET /v1/join"));
        println!("1. GET /v1/join: {status}: {body}");
    }
    // 1. Discovery.
    let req = discovery::Packet { sender: me, version, body: Body::Request }.seal();
    let (host_id, card) = if remote.is_some() { (0, String::new()) } else { (0..25)
        .find_map(|_| {
            disc.send_to(&req, target).ok()?;
            let (n, _) = disc.recv_from(&mut buf).ok()?;
            match discovery::Packet::open(&buf[..n]).ok()? {
                discovery::Packet { sender, body: Body::Response { card_hex }, .. } => Some((sender, card_hex)),
                _ => None,
            }
        })
        .unwrap_or_else(|| fail("no discovery response")) };
    if remote.is_none() {
        println!("1. discovery: host {host_id}, card {} bytes", card.len() / 2);
    }

    // 2. Offer over reliable LAN signalling.
    let local_ip: IpAddr = if target.ip().is_loopback() { target.ip() } else { "0.0.0.0".parse().unwrap() };
    let sock = UdpSocket::bind((local_ip, 0)).unwrap();
    let local = sock.local_addr().unwrap();
    let mut rtc = RtcConfig::new().set_crypto_provider(Arc::new(str0m_rust_crypto::default_provider())).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
    let mut api = rtc.sdp_api();
    let ch = api.add_channel(RELIABLE_CHANNEL.to_string());
    let (offer, pending) = api.apply().unwrap();
    let conn_id: u64 = rand::random();
    let text = Signal { kind: Kind::ConnectRequest, connection_id: conn_id, data: offer.to_sdp_string() }.to_string();
    let offer_pk =
        discovery::Packet { sender: me, version, body: Body::Reliable { recipient: host_id, nonce: 1, sequence: 1, data: text } }.seal();
    let mut acked = false;
    let answer = if let Some(addr) = &remote {
        let sdp = offer.to_sdp_string();
        let req = format!("POST /v1/join/{me} HTTP/1.1\r\nHost: x\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{sdp}", sdp.len());
        let (status, body) = http(addr, &req).unwrap_or_else(|| fail("no answer to the POST"));
        println!("2. POST /v1/join: {status}; a=identity {}", if body.contains("a=identity:") { "present" } else { "MISSING" });
        acked = true;
        Signal { kind: Kind::ConnectResponse, connection_id: conn_id, data: body.replace("a=identity:", "a=x-identity:") }
    } else { (0..50)
        .find_map(|_| {
            if !acked {
                disc.send_to(&offer_pk, target).ok()?;
            }
            let (n, from) = disc.recv_from(&mut buf).ok()?;
            match discovery::Packet::open(&buf[..n]).ok()?.body {
                Body::Ack { .. } => {
                    acked = true;
                    None
                }
                Body::Reliable { data, nonce, sequence, .. } => {
                    let ack = discovery::Packet { sender: me, version, body: Body::Ack { recipient: host_id, nonce, sequence } };
                    disc.send_to(&ack.seal(), from).ok()?;
                    Signal::parse(&data)
                }
                Body::Message { data, .. } => Signal::parse(&data),
                _ => None,
            }
        })
        .unwrap_or_else(|| fail("no answer to the offer")) };
    if answer.kind != Kind::ConnectResponse {
        fail(&format!("host answered {:?} {}", answer.kind, answer.data));
    }
    println!("2. signalling: offer acknowledged: {acked}, answer {} bytes", answer.data.len());
    rtc.sdp_api().accept_answer(pending, SdpAnswer::from_sdp_string(&answer.data).unwrap()).unwrap();

    // 3. WebRTC and the join sequence.
    let mut framing = Framing::INITIAL;
    let mut reasm = Reassembler::default();
    let mut chunks = 0;
    let mut step = 3;
    let mut out_queue: Vec<Vec<u8>> = Vec::new();
    let end = Instant::now() + Duration::from_secs(90);
    let pkt = |name: &str, v: serde_json::Value| Packet { id: s.id(name).unwrap(), payload: s.encode(name, &v).unwrap() };
    let mut spawned_at: Option<Instant> = None;
    let (mut pack_chunks, mut pack_got): (usize, usize) = (0, 0);
    let mut pack_bytes: Vec<u8> = Vec::new();
    let mut after: std::collections::BTreeMap<String, usize> = Default::default();
    let mut undecodable: std::collections::BTreeMap<String, usize> = Default::default();
    while Instant::now() < end {
        if let Some(t) = spawned_at {
            let listen = if std::env::var("AB_PROBE_COMMAND").is_ok() { 25 } else { 6 };
            if t.elapsed() > Duration::from_secs(listen) {
                println!("after spawn: {after:?}");
                if !undecodable.is_empty() {
                    println!("UNDECODABLE: {undecodable:?}");
                }
                println!("probe: joined");
                return;
            }
        }
        let deadline = loop {
            match rtc.poll_output().unwrap() {
                Output::Timeout(t) => break t,
                Output::Transmit(t) => {
                    let _ = sock.send_to(&t.contents, t.destination);
                }
                Output::Event(Event::ChannelOpen(id, _)) if id == ch => {
                    println!("{step}. WebRTC: reliable channel open");
                    step += 1;
                    let mut p = (2259i32).to_be_bytes().to_vec();
                    p.truncate(4);
                    out_queue.push(framing.encode(&[Packet { id: s.id("RequestNetworkSettings").unwrap(), payload: p }]));
                }
                Output::Event(Event::ChannelData(d)) => {
                    let Ok(Some(batch)) = reasm.push(&d.data) else { continue };
                    for p in framing.decode(&batch).unwrap_or_default() {
                        let name = s.name(p.id).unwrap_or("?").to_string();
                        match name.as_str() {
                            "NetworkSettings" => {
                                framing = Framing { compression: Some(Compression::Deflate), threshold: 256 };
                                let mut login = (2259i32).to_be_bytes().to_vec();
                                let req = json!({"probe": true}).to_string();
                                let mut w = ab_wire::Writer::new();
                                w.bedrock_string(&req);
                                login.extend(w.into_inner());
                                out_queue.push(framing.encode(&[Packet { id: s.id("Login").unwrap(), payload: login }]));
                            }
                            "ResourcePacksInfo" => {
                                let v = s.decode("ResourcePacksInfo", &p.payload).unwrap_or_default();
                                let packs = v["Resource Packs"].as_array().map(Vec::len).unwrap_or(0);
                                println!("{step}. packs offered: {packs}");
                                step += 1;
                                let code = if packs > 0 { 1 } else { 2 };
                                let r = Packet { id: s.id("ResourcePackClientResponse").unwrap(), payload: vec![code, 0, 0] };
                                out_queue.push(framing.encode(&[r]));
                            }
                            "ResourcePackDataInfo" => {
                                let v = s.decode("ResourcePackDataInfo", &p.payload).unwrap_or_default();
                                let pack_name = v["Resource Name"].as_str().unwrap_or("").to_string();
                                pack_chunks = v["Number of Chunks"].as_u64().unwrap_or(0) as usize;
                                println!("   pack info: {pack_name}, {pack_chunks} chunks");
                                for i in 0..pack_chunks {
                                    let req = pkt("ResourcePackChunkRequest", json!({"Resource Name": pack_name, "Chunk": i}));
                                    out_queue.push(framing.encode(&[req]));
                                }
                            }
                            "ResourcePackChunkData" => {
                                // Our decoder reads strings as text, so take the raw bytes after the header fields.
                                let v = s.decode("ResourcePackChunkData", &p.payload).unwrap_or_default();
                                let mut r = ab_wire::Reader::new(&p.payload);
                                let _ = r.bedrock_string();
                                let _ = r.bytes(4 + 8);
                                let n = r.varu32().unwrap_or(0) as usize;
                                pack_bytes.extend_from_slice(r.bytes(n).unwrap_or(&[]));
                                let _ = v;
                                pack_got += 1;
                                println!("   pack chunk {pack_got}/{pack_chunks}");
                                if pack_got == pack_chunks {
                                    println!("{step}. pack downloaded: {} bytes, {pack_chunks} chunks", pack_bytes.len());
                                    step += 1;
                                    let r = Packet { id: s.id("ResourcePackClientResponse").unwrap(), payload: vec![2, 0, 0] };
                                    out_queue.push(framing.encode(&[r]));
                                }
                            }
                            "ResourcePackStack" => {
                                let r = Packet { id: s.id("ResourcePackClientResponse").unwrap(), payload: vec![3, 0, 0] };
                                out_queue.push(framing.encode(&[r]));
                            }
                            "StartGame" => {
                                let v = s.decode("StartGame", &p.payload);
                                let custom = v.as_ref().ok().and_then(|v| v["Block Properties"].as_array().map(Vec::len)).unwrap_or(0);
                                println!("{step}. StartGame: {}, {custom} custom blocks", if v.is_ok() { "decodes" } else { "DOES NOT DECODE" });
                                step += 1;
                                out_queue.push(framing.encode(&[pkt("RequestChunkRadius", json!({"Chunk Radius": 6, "Max ChunkRadius": 6}))]));
                            }
                            "LevelChunk" => {
                                chunks += 1;
                                if spawned_at.is_some() {
                                    *after.entry(format!("LevelChunk dim {}", ab_wire::Reader::new(&p.payload).vari32().and_then(|_| Ok(0)).unwrap_or(0) + {
                                        let mut r = ab_wire::Reader::new(&p.payload);
                                        let _ = r.vari32();
                                        let _ = r.vari32();
                                        r.vari32().unwrap_or(-1)
                                    })).or_insert(0usize) += 1;
                                }
                                continue;
                            }
                            "ChangeDimension" => {
                                let v = s.decode("ChangeDimension", &p.payload).unwrap_or_default();
                                println!("   ChangeDimension to {}", v["Dimension ID"]["value"]);
                                chunks = 0;
                                continue;
                            }
                            "DimensionData" => {
                                let v = s.decode("DimensionData", &p.payload).unwrap_or_default();
                                let defs = v["Definitions"].as_object().map(|m| m.iter().map(|(k, d)| format!("{k} {}..{}", d["Minimum Y"], d["Minimum Y"].as_i64().unwrap_or(0) + d["Height Range"].as_i64().unwrap_or(0))).collect::<Vec<_>>()).unwrap_or_default();
                                println!("   DimensionData: {defs:?}");
                                continue;
                            }
                            _ if spawned_at.is_some() => {
                                *after.entry(name.clone()).or_insert(0usize) += 1;
                                if s.decode(&name, &p.payload).is_err() && name != "PlayerAuthInput" {
                                    *undecodable.entry(name.clone()).or_insert(0usize) += 1;
                                }
                                continue;
                            }
                            "PlayStatus" => {
                                let v = s.decode("PlayStatus", &p.payload).unwrap_or_default();
                                if v["Status"] == "PlayerSpawn" && spawned_at.is_none() {
                                    println!("{step}. spawn: after {chunks} chunks; listening 6 s more");
                                    spawned_at = Some(Instant::now());
                                    let msg = std::env::var("AB_PROBE_COMMAND").unwrap_or_else(|_| "hello from the probe".into());
                                    let hello = json!({"Localize?": false, "Body": {"variant": 1, "value": {"Message Type": "chat", "Player Name": "probe", "Message": msg}}});
                                    out_queue.push(framing.encode(&[pkt("Text", hello)]));
                                }
                            }
                            _ => {}
                        }
                        let ok = if s.decode(&name, &p.payload).is_ok() { "" } else { "  (DOES NOT DECODE)" };
                        println!("   <- {name} ({} bytes){ok}", p.payload.len());
                    }
                }
                _ => {}
            }
        };
        if let Some(b) = out_queue.first().cloned() {
            out_queue.remove(0);
            for f in fragment(&b, FRAGMENT_SIZE) {
                if let Some(mut c) = rtc.channel(ch) {
                    let _ = c.write(true, &f);
                }
            }
            continue;
        }
        let wait = deadline.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_millis(5));
        sock.set_read_timeout(Some(wait)).ok();
        let input = match sock.recv_from(&mut buf) {
            Ok((n, from)) => match Receive::new(Protocol::Udp, from, local, &buf[..n]) {
                Ok(r) => Input::Receive(Instant::now(), r),
                Err(_) => continue,
            },
            Err(_) => Input::Timeout(Instant::now()),
        };
        rtc.handle_input(input).unwrap();
    }
    fail("timed out before spawn");
}
