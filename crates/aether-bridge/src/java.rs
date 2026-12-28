//! The bridge's Java side for one player: connect to the NeoForge server as that player, vouched for
//! by the companion's token, run login and configuration, then pass play packets to the session.
//!
//! Handled here so the session never sees them: compression, login queries (answered "not
//! understood", as a vanilla client does), known packs, keep-alives, pings and chunk-batch acks.

use ab_java::conn::{self, JavaWriter};
use ab_java::{Dir, PacketIds, State};
use ab_wire::{Reader, Writer};
use std::io;
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

pub struct JavaConfig {
    pub server: String,
    pub secret: Vec<u8>,
    pub ids: Arc<PacketIds>,
}

pub enum JavaEvent {
    /// A play packet by name, with its payload.
    Play(String, Vec<u8>),
    /// The server ended the connection; the reason as plain text.
    Closed(String),
}

/// Sends play packets to the server.
#[derive(Clone)]
pub struct JavaOut {
    w: Arc<Mutex<JavaWriter>>,
    ids: Arc<PacketIds>,
}

impl JavaOut {
    pub fn send(&self, name: &str, payload: &[u8]) {
        let id = self.ids.id(State::Play, Dir::Serverbound, name);
        let _ = self.w.lock().unwrap().write(id, payload);
    }
}

pub fn connect(cfg: &JavaConfig, name: &str, xuid: u64) -> io::Result<(JavaOut, Receiver<JavaEvent>)> {
    let stream = TcpStream::connect(&cfg.server)?;
    let (mut r, w) = conn::split(stream)?;
    let w = Arc::new(Mutex::new(w));
    let ids = cfg.ids.clone();
    let (host, port) = cfg.server.rsplit_once(':').unwrap_or((&cfg.server, "25565"));
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let nonce = format!("{:016x}", rand::random::<u64>());
    let token = ab_java::token::make(&cfg.secret, name, xuid, unix, &nonce);

    // Handshake and login start.
    let mut hs = Writer::new();
    hs.java_varint(ab_java::PROTOCOL_VERSION);
    hs.java_string(&format!("{host}\0{token}"));
    hs.bytes(&port.parse::<u16>().unwrap_or(25565).to_be_bytes());
    hs.java_varint(2);
    let send = |w: &Arc<Mutex<JavaWriter>>, state, name: &str, p: &[u8]| w.lock().unwrap().write(ids.id(state, Dir::Serverbound, name), p);
    send(&w, State::Handshake, "intention", &hs.into_inner())?;
    let mut hello = Writer::new();
    hello.java_string(name);
    hello.bytes(&0u64.to_be_bytes());
    hello.bytes(&xuid.to_be_bytes());
    send(&w, State::Login, "hello", &hello.into_inner())?;

    // Login.
    loop {
        let (id, p) = r.read()?;
        match ids.name(State::Login, Dir::Clientbound, id).unwrap_or("") {
            "login_compression" => r.set_threshold(Reader::new(&p).java_varint().unwrap_or(-1)),
            "custom_query" => {
                let mut q = Reader::new(&p);
                let tx = q.java_varint().unwrap_or(0);
                let channel = q.java_string().unwrap_or("").to_string();
                let at = q.position();
                let mut a = Writer::new();
                a.java_varint(tx);
                if channel == "automodpack:handshake" {
                    // AutoModpack queues its second question after reading our first answer; answered
                    // too fast, login can move on before that question is out (and the server then
                    // fails to send it). A short pause, as a real client's would be.
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                match automodpack_answer(&channel, &p[at..]) {
                    Some(answer) => {
                        a.u8(1);
                        a.java_string(&answer);
                    }
                    None => a.u8(0), // not understood, as a vanilla client answers
                }
                send(&w, State::Login, "custom_query_answer", &a.into_inner())?;
            }
            "game_profile" => {
                send(&w, State::Login, "login_acknowledged", &[])?;
                break;
            }
            "login_disconnect" => return Err(io::Error::other(format!("refused at login: {}", json_text(&p)))),
            "hello" => return Err(io::Error::other("the server wants a Mojang login: is the companion installed, and the secret the same?")),
            _ => {}
        }
    }

    // Configuration.
    let mut info = Writer::new();
    info.java_string("en_us");
    info.u8(10); // view distance
    info.java_varint(0); // chat: full
    info.u8(1); // colours
    info.u8(0x7f); // skin parts
    info.java_varint(1); // right hand
    info.u8(0); // no text filtering
    info.u8(1); // listed
    send(&w, State::Configuration, "client_information", &info.into_inner())?;
    loop {
        let (id, p) = r.read()?;
        match ids.name(State::Configuration, Dir::Clientbound, id).unwrap_or("") {
            "select_known_packs" => send(&w, State::Configuration, "select_known_packs", &vanilla_packs_only(&p))?,
            "keep_alive" => send(&w, State::Configuration, "keep_alive", &p)?,
            "ping" => send(&w, State::Configuration, "pong", &p)?,
            "finish_configuration" => {
                send(&w, State::Configuration, "finish_configuration", &[])?;
                break;
            }
            "disconnect" => return Err(io::Error::other(format!("refused in configuration: {}", nbt_text(&p)))),
            _ => {}
        }
    }

    // Play: a reader thread forwards packets.
    let (tx, rx): (Sender<JavaEvent>, Receiver<JavaEvent>) = mpsc::channel();
    let out = JavaOut { w: w.clone(), ids: ids.clone() };
    let out2 = out.clone();
    std::thread::spawn(move || {
        loop {
            let (id, p) = match r.read() {
                Ok(x) => x,
                Err(e) => {
                    let _ = tx.send(JavaEvent::Closed(e.to_string()));
                    return;
                }
            };
            let name = ids.name(State::Play, Dir::Clientbound, id).unwrap_or("?").to_string();
            match name.as_str() {
                "keep_alive" => out2.send("keep_alive", &p),
                "ping" => out2.send("pong", &p),
                "chunk_batch_finished" => out2.send("chunk_batch_received", &20.0f32.to_be_bytes()),
                "disconnect" => {
                    let _ = tx.send(JavaEvent::Closed(nbt_text(&p)));
                    return;
                }
                _ => {}
            }
            if tx.send(JavaEvent::Play(name, p)).is_err() {
                return;
            }
        }
    });
    Ok((out, rx))
}

/// AutoModpack's login check (its two login queries, JSON in a string). The handshake gets our
/// loader and the server's own AutoModpack version back; the data query gets "false": nothing to
/// install, since a Bedrock player gets content as add-ons, not Java mods. Read from AutoModpack's
/// behaviour (LGPL-3.0), not its code.
fn automodpack_answer(channel: &str, payload: &[u8]) -> Option<String> {
    let text = Reader::new(payload).java_string().ok()?.to_string();
    match channel {
        "automodpack:handshake" => {
            let v: serde_json::Value = serde_json::from_str(&text).ok()?;
            Some(
                serde_json::json!({
                    "loaders": ["neoforge"],
                    "amVersion": v.get("amVersion").and_then(|x| x.as_str()).unwrap_or(""),
                    "mcVersion": v.get("mcVersion").and_then(|x| x.as_str()).unwrap_or("1.21.1"),
                })
                .to_string(),
            )
        }
        "automodpack:data" => Some("false".into()),
        _ => None,
    }
}

/// Of the packs the server offers, claim only Minecraft's own (a vanilla client has those); the
/// server then sends every mod's registry data in full.
fn vanilla_packs_only(p: &[u8]) -> Vec<u8> {
    let mut r = Reader::new(p);
    let n = r.java_varint().unwrap_or(0);
    let mut keep = Vec::new();
    for _ in 0..n {
        let (Ok(ns), Ok(id), Ok(v)) = (r.java_string(), r.java_string(), r.java_string()) else { break };
        if ns == "minecraft" {
            keep.push((ns.to_string(), id.to_string(), v.to_string()));
        }
    }
    let mut w = Writer::new();
    w.java_varint(keep.len() as i32);
    for (a, b, c) in keep {
        w.java_string(&a);
        w.java_string(&b);
        w.java_string(&c);
    }
    w.into_inner()
}

/// Plain text from a JSON text component (login disconnects send JSON).
fn json_text(p: &[u8]) -> String {
    let s = Reader::new(p).java_string().unwrap_or("").to_string();
    serde_json::from_str::<serde_json::Value>(&s).map(|v| flatten_json(&v)).unwrap_or(s)
}

fn flatten_json(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Object(o) => {
            let mut s = o.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
            if let Some(t) = o.get("translate").and_then(|t| t.as_str()) {
                s.push_str(t);
            }
            for e in o.get("extra").and_then(|e| e.as_array()).into_iter().flatten() {
                s.push_str(&flatten_json(e));
            }
            s
        }
        serde_json::Value::Array(a) => a.iter().map(flatten_json).collect(),
        _ => String::new(),
    }
}

/// Plain text from a network NBT text component: every string value in order, which covers
/// `text`, `translate` and `extra` well enough for chat and disconnect reasons.
pub fn nbt_text(p: &[u8]) -> String {
    let mut out = String::new();
    let mut r = Reader::new(p);
    let _ = collect(&mut r, &mut out, true);
    out
}

fn collect(r: &mut Reader, out: &mut String, root: bool) -> Result<(), ab_wire::WireError> {
    let t = r.u8()?;
    if t == 8 && root {
        let n = u16::from_be_bytes(r.bytes(2)?.try_into().unwrap()) as usize;
        out.push_str(&String::from_utf8_lossy(r.bytes(n)?));
        return Ok(());
    }
    payload(r, t, out, "")
}

fn payload(r: &mut Reader, t: u8, out: &mut String, key: &str) -> Result<(), ab_wire::WireError> {
    let be_u16 = |r: &mut Reader| -> Result<usize, ab_wire::WireError> { Ok(u16::from_be_bytes(r.bytes(2)?.try_into().unwrap()) as usize) };
    let be_i32 = |r: &mut Reader| -> Result<i32, ab_wire::WireError> { Ok(i32::from_be_bytes(r.bytes(4)?.try_into().unwrap())) };
    match t {
        1 => drop(r.bytes(1)?),
        2 => drop(r.bytes(2)?),
        3 | 5 => drop(r.bytes(4)?),
        4 | 6 => drop(r.bytes(8)?),
        7 => {
            let n = be_i32(r)?.max(0) as usize;
            r.bytes(n)?;
        }
        8 => {
            let n = be_u16(r)?;
            let s = String::from_utf8_lossy(r.bytes(n)?).into_owned();
            if matches!(key, "text" | "translate" | "") {
                out.push_str(&s);
            }
        }
        9 => {
            let et = r.u8()?;
            let n = be_i32(r)?.max(0);
            for _ in 0..n {
                payload(r, et, out, "")?;
            }
        }
        10 => loop {
            let ct = r.u8()?;
            if ct == 0 {
                break;
            }
            let n = be_u16(r)?;
            let k = String::from_utf8_lossy(r.bytes(n)?).into_owned();
            payload(r, ct, out, &k)?;
        },
        11 => {
            let n = be_i32(r)?.max(0) as usize;
            r.bytes(n * 4)?;
        }
        12 => {
            let n = be_i32(r)?.max(0) as usize;
            r.bytes(n * 8)?;
        }
        _ => {}
    }
    Ok(())
}
