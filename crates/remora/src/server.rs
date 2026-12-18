//! The localhost web view: serves the browser build of the renderer and streams one terminal
//! session to it over a WebSocket.
//!
//! The socket can type into a terminal, so it is fenced: the listener binds 127.0.0.1 only,
//! the Host and Origin headers must name it, and the WebSocket must carry the key. The key
//! travels in the link's fragment and the WebSocket subprotocol, never in a URL the server
//! or a log would see.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;
use std::sync::Arc;
use std::time::Duration;

use tungstenite::protocol::Role;
use tungstenite::{Message, WebSocket};

use crate::hub::Hub;
use crate::session::{Msg, Session};

/// Where `cargo xtask web` puts the browser build.
fn dist() -> PathBuf {
    if let Some(dir) = std::env::var_os("REMORA_WEB_DIR") {
        return PathBuf::from(dir);
    }
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("web")));
    match beside_exe {
        Some(dir) if dir.join("remora.js").is_file() => dir,
        _ => PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/dist")),
    }
}

fn new_key() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("no random source: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The running listener: where it is and the key its links carry.
pub struct Web {
    pub port: u16,
    key: String,
}

impl Web {
    /// The link that shows one session in a browser.
    pub fn link(&self, session_id: u32) -> String {
        format!(
            "http://127.0.0.1:{}/#k={}&s={session_id}",
            self.port, self.key
        )
    }
}

/// Starts the listener for all sessions of the hub.
pub fn start(hub: Arc<Hub>, port: u16) -> Result<Web, String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
        .map_err(|e| format!("cannot listen on 127.0.0.1: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let key = new_key()?;
    let web = Web {
        port,
        key: key.clone(),
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let hub = hub.clone();
            let key = key.clone();
            std::thread::spawn(move || {
                let _ = handle(stream, port, &key, &hub);
            });
        }
    });
    Ok(web)
}

pub fn open_in_browser(link: &str) {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = cmd.arg(link).spawn();
}

struct Request {
    path: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16384 || stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    if first.next()? != "GET" {
        return None;
    }
    let path = first.next()?.split('?').next()?.to_string();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Some(Request { path, headers })
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn handle(mut stream: TcpStream, port: u16, key: &str, hub: &Hub) -> std::io::Result<()> {
    let Some(req) = read_request(&mut stream) else {
        return respond(&mut stream, "400 Bad Request", "text/plain", b"bad request");
    };
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let host_ok = req
        .header("host")
        .is_some_and(|h| hosts.iter().any(|x| x == h));
    if !host_ok {
        return respond(&mut stream, "403 Forbidden", "text/plain", b"wrong host");
    }

    if let Some(id) = req.path.strip_prefix("/ws/") {
        let origin_ok = req
            .header("origin")
            .is_some_and(|o| hosts.iter().any(|h| o == format!("http://{h}")));
        let key_ok = req
            .header("sec-websocket-protocol")
            .is_some_and(|p| same(p.trim(), key));
        let ws_key = req.header("sec-websocket-key");
        let (true, true, Some(ws_key)) = (origin_ok, key_ok, ws_key) else {
            return respond(&mut stream, "403 Forbidden", "text/plain", b"refused");
        };
        // Looked up only after the checks, so an outsider learns nothing about sessions.
        let Some(session) = id.parse().ok().and_then(|id| hub.get(id)) else {
            return respond(
                &mut stream,
                "404 Not Found",
                "text/plain",
                b"no such session",
            );
        };
        let accept = tungstenite::handshake::derive_accept_key(ws_key.as_bytes());
        write!(
            stream,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: {key}\r\n\r\n"
        )?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_millis(10)))?;
        let ws = WebSocket::from_raw_socket(stream, Role::Server, None);
        stream_session(ws, &session);
        return Ok(());
    }

    let (file, kind) = match req.path.as_str() {
        "/" | "/index.html" => ("index.html", "text/html; charset=utf-8"),
        "/remora.js" => ("remora.js", "text/javascript"),
        "/remora_bg.wasm" => ("remora_bg.wasm", "application/wasm"),
        _ => return respond(&mut stream, "404 Not Found", "text/plain", b"not found"),
    };
    match std::fs::read(dist().join(file)) {
        Ok(body) => respond(&mut stream, "200 OK", kind, &body),
        Err(_) => respond(
            &mut stream,
            "503 Service Unavailable",
            "text/plain",
            b"The web view is not built yet. Run: cargo xtask web",
        ),
    }
}

/// Sends the session to one browser tab and takes its key presses, until either side ends.
fn stream_session(mut ws: WebSocket<TcpStream>, session: &Session) {
    let (cols, rows, state, rx) = session.subscribe();
    if ws
        .send(Message::text(format!("size {cols} {rows}")))
        .is_err()
        || ws.send(Message::binary(state)).is_err()
    {
        return;
    }
    loop {
        let mut sent = false;
        loop {
            let msg = match rx.try_recv() {
                Ok(Msg::Output(bytes)) => Message::binary(bytes),
                Ok(Msg::Size(c, r)) => Message::text(format!("size {c} {r}")),
                Ok(Msg::Exited) | Err(TryRecvError::Disconnected) => {
                    let _ = ws.send(Message::text("exited"));
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return;
                }
                Err(TryRecvError::Empty) => break,
            };
            if ws.write(msg).is_err() {
                return;
            }
            sent = true;
        }
        if sent && ws.flush().is_err() {
            return;
        }
        match ws.read() {
            Ok(Message::Binary(bytes)) => session.write(&bytes),
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return,
        }
    }
}
