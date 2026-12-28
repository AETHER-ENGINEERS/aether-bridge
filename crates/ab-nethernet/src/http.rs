//! NetherNet signalling for remote servers (Mojang's NetherNet onboarding guide): on the server's TCP
//! port, `GET /v1/join` answers with the server card as JSON (any 2xx = NetherNet is spoken here),
//! and `POST /v1/join/{networkId}` takes the client's SDP offer and returns the SDP answer. One
//! request per connection is enough: the client sends exactly one per attempt.
//!
//! This is how consoles reach a server they don't see on their own network: a phone app shows a LAN
//! game and hands the console the server's address, and the console signals here. Consoles from
//! 26.70 do these two requests over HTTPS only, with a certificate for a host name; give the
//! certificate and key files and the bridge serves HTTPS.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;

pub struct Handlers {
    /// The GET /v1/join body.
    pub info: Box<dyn Fn() -> String + Send + Sync>,
    /// An offer (client address, offer SDP) → the answer SDP, or None to refuse.
    pub offer: Box<dyn Fn(SocketAddr, &str) -> Option<String> + Send + Sync>,
}

/// A TLS certificate chain and private key (PEM files the host supplies).
pub fn tls_config(cert_pem: &std::path::Path, key_pem: &std::path::Path) -> Result<Arc<rustls::ServerConfig>, String> {
    let certs: Vec<_> = rustls_pemfile::certs(&mut BufReader::new(std::fs::File::open(cert_pem).map_err(|e| format!("{}: {e}", cert_pem.display()))?))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(std::fs::File::open(key_pem).map_err(|e| format!("{}: {e}", key_pem.display()))?))
        .map_err(|e| e.to_string())?
        .ok_or("no private key in the key file")?;
    #[allow(deprecated)]
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(cfg))
}

/// Serve signalling on `bind` (with TLS when `tls` is given), one thread per connection.
pub fn serve(bind: SocketAddr, tls: Option<Arc<rustls::ServerConfig>>, h: Arc<Handlers>) -> std::io::Result<()> {
    let listener = TcpListener::bind(bind)?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let h = h.clone();
            let tls = tls.clone();
            std::thread::spawn(move || {
                let peer = stream.peer_addr().ok();
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                let Some(peer) = peer else { return };
                match tls {
                    Some(cfg) => {
                        let Ok(conn) = rustls::ServerConnection::new(cfg) else { return };
                        let mut s = rustls::StreamOwned::new(conn, stream);
                        let _ = handle(&mut s, peer, &h);
                    }
                    None => {
                        let mut s = stream;
                        let _ = handle(&mut s, peer, &h);
                    }
                }
            });
        }
    });
    Ok(())
}

fn handle<S: Read + Write>(s: &mut S, peer: SocketAddr, h: &Handlers) -> std::io::Result<()> {
    let mut r = BufReader::new(&mut *s);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        if r.read_line(&mut header)? == 0 || header == "\r\n" || header == "\n" {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; length.min(64 * 1024)];
    r.read_exact(&mut body)?;
    drop(r);
    let (status, ctype, out) = match (method, path) {
        ("GET", "/v1/join") => ("200 OK", "application/json", (h.info)()),
        ("POST", p) if p.starts_with("/v1/join/") => match (h.offer)(peer, &String::from_utf8_lossy(&body)) {
            Some(answer) => ("200 OK", "application/sdp", answer),
            None => ("503 Service Unavailable", "text/plain", "busy".to_string()),
        },
        _ => ("404 Not Found", "text/plain", "not here".to_string()),
    };
    let resp = format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
    s.write_all(resp.as_bytes())?;
    s.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn join_info_and_offer() {
        let h = Arc::new(Handlers { info: Box::new(|| r#"{"name":"t"}"#.into()), offer: Box::new(|_, o| Some(format!("answer to {o}"))) });
        let port = { TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() };
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        serve(addr, None, h).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let get = |req: &str| {
            let mut c = TcpStream::connect(addr).unwrap();
            c.write_all(req.as_bytes()).unwrap();
            let mut s = String::new();
            c.read_to_string(&mut s).unwrap();
            s
        };
        assert!(get("GET /v1/join HTTP/1.1\r\nHost: x\r\n\r\n").ends_with(r#"{"name":"t"}"#));
        assert!(get("POST /v1/join/42 HTTP/1.1\r\nContent-Length: 5\r\n\r\nhello").ends_with("answer to hello"));
        assert!(get("GET /nope HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
    }
}
