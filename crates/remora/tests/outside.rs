//! The outside address (#163) through the real listener: what gets in through it, what
//! is refused, and that without it the checks are what they always were. A small proxy
//! here stands in for Tailscale Serve: it keeps the Host, drops any `Tailscale-*`
//! header the client sent and sets its own, as Serve does.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use remora_ui::hub::Hub;
use remora_ui::outside::{self, Outside};
use remora_ui::server::{self, Web};
use remora_ui::session::Clock;
use serde_json::json;

const HOST: &str = "box.example.ts.net";
const ORIGIN: &str = "https://box.example.ts.net";
const LOGIN: &str = "me@example.com";

fn state(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join(format!("outside-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn set(dir: &Path) {
    let o = Outside::parse(ORIGIN, Some(LOGIN)).unwrap();
    outside::save(dir, &o).unwrap();
}

fn listen(dir: Option<&Path>) -> Arc<Web> {
    let hub = Hub::new(Clock::real(), || {});
    server::start_in(hub, 0, dir).unwrap()
}

/// The status line of the answer to one raw request.
fn raw(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while !answer.ends_with(b"\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => answer.push(byte[0]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&answer).trim().to_string()
}

/// A request with these header lines (each ending in \r\n).
fn get(path: &str, headers: &str) -> String {
    format!("GET {path} HTTP/1.1\r\n{headers}\r\n")
}

fn ws_headers(key: &str) -> String {
    format!(
        "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Protocol: {key}\r\n"
    )
}

fn ctl_post(host: &str, key: &str, extra: &str) -> String {
    format!(
        "POST /ctl HTTP/1.1\r\nHost: {host}\r\nX-Remora-Key: {key}\r\n{extra}\
         Content-Length: 14\r\n\r\n{{\"cmd\":\"list\"}}"
    )
}

const OK: &str = "HTTP/1.1 200 OK";
const UP: &str = "HTTP/1.1 101 Switching Protocols";
const NO: &str = "HTTP/1.1 403 Forbidden";

/// What the listener answers on its own names, today and with any setting: a table of
/// requests, each with the answer it always got.
fn local_table(web: &Web) -> Vec<(String, &'static str)> {
    let (port, key) = (web.port, web.key());
    let here = format!("127.0.0.1:{port}");
    let origin = format!("Origin: http://{here}\r\n");
    vec![
        (get("/", &format!("Host: {here}\r\n")), OK),
        (get("/", &format!("Host: localhost:{port}\r\n")), OK),
        (get("/", "Host: evil.example\r\n"), NO),
        (get("/", &format!("Host: {HOST}\r\n")), NO),
        (get("/", ""), NO),
        (
            get(
                "/ws",
                &format!("Host: {here}\r\n{origin}{}", ws_headers(&key)),
            ),
            UP,
        ),
        (
            get(
                "/ws",
                &format!("Host: {here}\r\n{origin}{}", ws_headers("old")),
            ),
            NO,
        ),
        (
            get(
                "/ws",
                &format!("Host: {here}\r\nOrigin: {ORIGIN}\r\n{}", ws_headers(&key)),
            ),
            NO,
        ),
        (
            get(
                "/ws",
                &format!(
                    "Host: {here}\r\nOrigin: http://evil.example\r\n{}",
                    ws_headers(&key)
                ),
            ),
            NO,
        ),
        (ctl_post(&here, &key, ""), OK),
        (ctl_post(&here, "old", ""), NO),
        (ctl_post(&here, &key, &origin), NO),
        (ctl_post(HOST, &key, ""), NO),
    ]
}

fn check(web: &Web, table: &[(String, &str)]) {
    for (request, want) in table {
        assert_eq!(&raw(web.port, request), want, "for:\n{request}");
    }
}

#[test]
fn without_an_address_the_checks_are_what_they_always_were() {
    // No state folder (a scenario, a test) and a state folder without the setting.
    let bare = listen(None);
    check(&bare, &local_table(&bare));
    let dir = state("none");
    let web = listen(Some(&dir));
    check(&web, &local_table(&web));
    // Everything the outside address would bring is a wrong host.
    let through = format!(
        "Host: {HOST}\r\nOrigin: {ORIGIN}\r\nTailscale-User-Login: {LOGIN}\r\n{}",
        ws_headers(&web.key())
    );
    assert_eq!(raw(web.port, &get("/ws", &through)), NO);
    assert_eq!(raw(web.port, &get("/", &through)), NO);
    // And no key is kept.
    assert_eq!(outside::kept_key(&dir), None);
}

#[test]
fn with_an_address_the_listeners_own_names_answer_as_before() {
    let dir = state("local-same");
    set(&dir);
    let web = listen(Some(&dir));
    check(&web, &local_table(&web));
}

/// The headers of a request that comes through the outside address, as Serve sends it.
fn through(login: &str) -> String {
    format!("Host: {HOST}\r\nTailscale-User-Login: {login}\r\n")
}

#[test]
fn through_the_address_only_its_origin_its_login_and_the_key_get_in() {
    let dir = state("through");
    set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let ws = |headers: String| raw(web.port, &get("/ws", &headers));
    let page = |headers: String| raw(web.port, &get("/", &headers));
    let origin = format!("Origin: {ORIGIN}\r\n");
    // The way in: the page, and the view with its key.
    assert_eq!(page(through(LOGIN)), OK);
    assert_eq!(
        ws(format!("{}{origin}{}", through(LOGIN), ws_headers(&key))),
        UP
    );
    // A missing or old key.
    let no_key = "Upgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    assert_eq!(ws(format!("{}{origin}{no_key}", through(LOGIN))), NO);
    assert_eq!(
        ws(format!(
            "{}{origin}{}",
            through(LOGIN),
            ws_headers("0123456789abcdef0123456789abcdef")
        )),
        NO
    );
    // A foreign Origin, the listener's own, none, or two.
    for other in [
        "Origin: https://evil.example\r\n".to_string(),
        format!("Origin: http://127.0.0.1:{}\r\n", web.port),
        "Origin: http://box.example.ts.net\r\n".to_string(),
        "Origin: https://box.example.ts.net.evil.example\r\n".to_string(),
        String::new(),
        format!("{origin}{origin}"),
    ] {
        assert_eq!(
            ws(format!("{}{other}{}", through(LOGIN), ws_headers(&key))),
            NO,
            "{other}"
        );
    }
    // A missing, wrong or doubled login, on every path.
    let host = format!("Host: {HOST}\r\n");
    for headers in [
        host.clone(),
        through("you@example.com"),
        through("ME@example.com"),
        format!("{}Tailscale-User-Login: {LOGIN}\r\n", through(LOGIN)),
        format!(
            "{}Tailscale-User-Login: you@example.com\r\n",
            through(LOGIN)
        ),
    ] {
        assert_eq!(page(headers.clone()), NO, "{headers}");
        assert_eq!(
            ws(format!("{headers}{origin}{}", ws_headers(&key))),
            NO,
            "{headers}"
        );
    }
    // A foreign Host, or the address said twice.
    assert_eq!(
        page(format!(
            "Host: evil.example\r\nTailscale-User-Login: {LOGIN}\r\n"
        )),
        NO
    );
    assert_eq!(page(format!("{}Host: {HOST}\r\n", through(LOGIN))), NO);
}

#[test]
fn a_request_marked_as_public_is_refused_whatever_the_mark_says() {
    let dir = state("funnel");
    set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    for mark in ["?1", "?0", "0", "false", ""] {
        let marked = format!("{}Tailscale-Funnel-Request: {mark}\r\n", through(LOGIN));
        assert_eq!(raw(web.port, &get("/", &marked)), NO, "{mark}");
        let ws = format!("{marked}Origin: {ORIGIN}\r\n{}", ws_headers(&key));
        assert_eq!(raw(web.port, &get("/ws", &ws)), NO, "{mark}");
    }
}

#[test]
fn ctl_is_refused_through_the_address_even_with_the_key() {
    let dir = state("ctl");
    set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let with_login = format!("Tailscale-User-Login: {LOGIN}\r\n");
    assert_eq!(raw(web.port, &ctl_post(HOST, &key, &with_login)), NO);
    assert_eq!(raw(web.port, &ctl_post(HOST, &key, "")), NO);
    // Here it still works.
    let here = format!("127.0.0.1:{}", web.port);
    assert_eq!(raw(web.port, &ctl_post(&here, &key, "")), OK);
}

#[test]
fn forwarded_headers_decide_nothing() {
    let dir = state("forwarded");
    set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let forwarded = format!(
        "X-Forwarded-Host: {HOST}\r\nX-Forwarded-Proto: https\r\nX-Forwarded-For: 127.0.0.1\r\n"
    );
    // They do not make a foreign Host the address.
    let foreign = format!("Host: evil.example\r\nTailscale-User-Login: {LOGIN}\r\n{forwarded}");
    assert_eq!(raw(web.port, &get("/", &foreign)), NO);
    // Nor the address local, for ctl.
    let local = format!(
        "X-Forwarded-Host: 127.0.0.1:{}\r\nTailscale-User-Login: {LOGIN}\r\n",
        web.port
    );
    assert_eq!(raw(web.port, &ctl_post(HOST, &key, &local)), NO);
    // Nor do they stand in for the Origin.
    let ws = format!(
        "{}X-Forwarded-Host: {HOST}\r\n{}",
        through(LOGIN),
        ws_headers(&key)
    );
    assert_eq!(raw(web.port, &get("/ws", &ws)), NO);
}

#[test]
fn the_login_is_on_top_of_the_key_never_instead() {
    // A program on this machine can send the login header itself.
    let dir = state("forged");
    set(&dir);
    let web = listen(Some(&dir));
    let forged = format!(
        "{}Origin: {ORIGIN}\r\n{}",
        through(LOGIN),
        ws_headers("forged")
    );
    assert_eq!(raw(web.port, &get("/ws", &forged)), NO);
}

#[test]
fn the_key_is_kept_while_an_address_is_set_and_goes_with_it() {
    let dir = state("kept");
    set(&dir);
    let first = listen(Some(&dir)).key();
    // Another run with the setting: the same key, so a bookmark goes on working.
    assert_eq!(listen(Some(&dir)).key(), first);
    assert_eq!(outside::kept_key(&dir).as_deref(), Some(first.as_str()));
    // The setting taken away: the key goes with it, and the next run makes a new one.
    outside::remove(&dir).unwrap();
    let after = listen(Some(&dir)).key();
    assert_ne!(after, first);
    assert_eq!(outside::kept_key(&dir), None);
    // Set again: the key of that run is kept from then on.
    set(&dir);
    let again = listen(Some(&dir)).key();
    assert_eq!(listen(Some(&dir)).key(), again);
}

/// A browser view's socket, opened through `port` (the listener or the proxy) with this
/// Host, Origin and key.
fn view(
    port: u16,
    host: &str,
    origin: &str,
    key: &str,
) -> Result<tungstenite::WebSocket<TcpStream>, String> {
    use tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://{host}/ws").into_client_request().unwrap();
    let headers = request.headers_mut();
    headers.insert("Origin", origin.parse().unwrap());
    headers.insert("Sec-WebSocket-Protocol", key.parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    tungstenite::client(request, stream)
        .map(|(ws, _)| ws)
        .map_err(|e| e.to_string())
}

/// Reads until the board's list comes, or the connection ends.
fn board(ws: &mut tungstenite::WebSocket<TcpStream>) -> Option<serde_json::Value> {
    loop {
        let message = ws.read().ok()?;
        if let Ok(value) =
            serde_json::from_str::<serde_json::Value>(message.to_text().unwrap_or(""))
        {
            if value["sessions"].is_array() {
                return Some(value);
            }
        }
    }
}

/// Whether the connection ends (remora closed it) within a few seconds.
fn cut_off(ws: &mut tungstenite::WebSocket<TcpStream>) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        match ws.read() {
            Ok(tungstenite::Message::Close(_)) | Err(_) => return true,
            Ok(_) => {}
        }
    }
    false
}

#[test]
fn a_new_key_cuts_off_the_views_open_now_and_refuses_the_old_link() {
    let dir = state("new-key");
    set(&dir);
    let web = listen(Some(&dir));
    let old = web.key();
    let here = format!("127.0.0.1:{}", web.port);
    let mut open = view(web.port, &here, &format!("http://{here}"), &old).unwrap();
    assert!(board(&mut open).is_some());
    let said = server::ctl_request(web.port, &old, &json!({"cmd": "new-key"})).unwrap();
    assert!(said["said"].as_str().unwrap().contains("cut off"), "{said}");
    assert!(cut_off(&mut open));
    let new = web.key();
    assert_ne!(new, old);
    assert!(view(web.port, &here, &format!("http://{here}"), &old).is_err());
    assert!(view(web.port, &here, &format!("http://{here}"), &new).is_ok());
    // Kept, so the next run has it.
    assert_eq!(outside::kept_key(&dir), Some(new));
}

#[test]
fn taking_the_address_away_cuts_every_view_off_at_once() {
    let dir = state("taken-away");
    set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let here = format!("127.0.0.1:{}", web.port);
    let mut open = view(web.port, &here, &format!("http://{here}"), &key).unwrap();
    assert!(board(&mut open).is_some());
    outside::remove(&dir).unwrap();
    let said = server::ctl_request(web.port, &key, &json!({"cmd": "outside"})).unwrap();
    assert!(
        said["said"]
            .as_str()
            .unwrap()
            .contains("no outside address"),
        "{said}"
    );
    assert!(cut_off(&mut open));
    assert_ne!(web.key(), key);
    assert_eq!(outside::kept_key(&dir), None);
    assert_eq!(web.outside(), None);
    let page = through(LOGIN);
    assert_eq!(raw(web.port, &get("/", &page)), "HTTP/1.1 403 Forbidden");
}

/// A stand-in for Tailscale Serve on its own port: each connection is handed on to the
/// listener with the client's Host kept, any `Tailscale-*` header of the client dropped
/// and its own added, then bytes both ways.
fn proxy(to: u16, add: &'static str) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut client = client;
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if client.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head).to_string();
                let mut lines: Vec<&str> = text
                    .split("\r\n")
                    .filter(|l| !l.to_ascii_lowercase().starts_with("tailscale-"))
                    .filter(|l| !l.is_empty())
                    .collect();
                lines.extend(add.split("\r\n").filter(|l| !l.is_empty()));
                let head = format!("{}\r\n\r\n", lines.join("\r\n"));
                let mut remora = TcpStream::connect(("127.0.0.1", to)).unwrap();
                remora.write_all(head.as_bytes()).unwrap();
                let (mut up_from, mut up_to) =
                    (client.try_clone().unwrap(), remora.try_clone().unwrap());
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut up_from, &mut up_to);
                });
                let _ = std::io::copy(&mut remora, &mut client);
            });
        }
    });
    port
}

#[test]
fn a_view_through_a_proxy_like_tailscale_serve_gets_the_board() {
    let dir = state("proxy");
    set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let serve = proxy(web.port, "Tailscale-User-Login: me@example.com\r\n");
    let mut ws = view(serve, HOST, ORIGIN, &key).unwrap();
    let list = board(&mut ws).expect("the board through the proxy");
    assert!(list["sessions"].is_array());
    // A command through it gets its answer back through it: there is no terminal 7.
    ws.send(tungstenite::Message::text("move 7 1")).unwrap();
    let answer = loop {
        let message = ws.read().unwrap();
        let text = message.to_text().unwrap_or("").to_string();
        if text.contains("message") {
            break text;
        }
    };
    assert!(answer.contains("nowhere to move it"), "{answer}");
    // Another login, a public request or another page: refused through the same proxy.
    let other = proxy(web.port, "Tailscale-User-Login: you@example.com\r\n");
    assert!(view(other, HOST, ORIGIN, &key).is_err());
    let funnel = proxy(
        web.port,
        "Tailscale-User-Login: me@example.com\r\nTailscale-Funnel-Request: ?1\r\n",
    );
    assert!(view(funnel, HOST, ORIGIN, &key).is_err());
    assert!(view(serve, HOST, "https://evil.example", &key).is_err());
    assert!(view(serve, HOST, ORIGIN, "old").is_err());
    // A proxy that names no login: refused.
    let bare = proxy(web.port, "");
    assert!(view(bare, HOST, ORIGIN, &key).is_err());
}
