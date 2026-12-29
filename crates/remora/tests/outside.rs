//! The outside address (#163) through the real listeners: what gets in by the outside
//! door, what is refused at either door, and that without an address the checks are
//! what they always were. A small proxy here stands in for Tailscale Serve: it keeps
//! the Host, drops any `Tailscale-*` header the client sent and sets its own, as Serve
//! does.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use remora_ui::hub::Hub;
use remora_ui::outside::{self, Outside};
use remora_ui::server::{self, Patient, Web};
use remora_ui::session::Clock;
use serde_json::json;

/// A browser view's socket. `Patient`: a signal does not end a read or write on it
/// (on Linux one breaks a wait with a timeout), within the time limit set on it.
type View = tungstenite::WebSocket<Patient<TcpStream>>;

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

/// A port nothing listens on just now.
fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Sets the address, with its door on a port of its own for this test.
fn set(dir: &Path) -> u16 {
    set_as(dir, ORIGIN, LOGIN, free_port())
}

fn set_as(dir: &Path, address: &str, login: &str, port: u16) -> u16 {
    let o = Outside::parse(address, Some(login))
        .unwrap()
        .on_port(&port.to_string())
        .unwrap();
    outside::save(dir, &o).unwrap();
    port
}

fn listen(dir: Option<&Path>) -> Arc<Web> {
    let hub = Hub::new(Clock::real(), || {});
    server::start_in(hub, 0, dir).unwrap()
}

/// The whole answer to one raw request, or its status line once it upgraded.
fn answer(port: u16, request: &str) -> String {
    let mut stream = Patient(TcpStream::connect(("127.0.0.1", port)).unwrap());
    stream
        .0
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while let Ok(1) = stream.read(&mut byte) {
        answer.push(byte[0]);
        if answer.starts_with(b"HTTP/1.1 101") && answer.ends_with(b"\r\n") {
            break;
        }
    }
    String::from_utf8_lossy(&answer).to_string()
}

/// The status line of the answer.
fn raw(port: u16, request: &str) -> String {
    let answer = answer(port, request);
    answer.lines().next().unwrap_or("").to_string()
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

/// A path every remora serves, its page built or not (CI tests do not build it). A
/// refusal comes before any path is looked at.
const PAGE: &str = "/favicon.png";

const OK: &str = "HTTP/1.1 200 OK";
const UP: &str = "HTTP/1.1 101 Switching Protocols";
const NO: &str = "HTTP/1.1 403 Forbidden";

/// What remora's own door answers, today and with any setting: a table of requests,
/// each with the answer it always got.
fn local_table(web: &Web) -> Vec<(String, &'static str)> {
    let (port, key) = (web.port, web.key());
    let here = format!("127.0.0.1:{port}");
    let origin = format!("Origin: http://{here}\r\n");
    vec![
        (get(PAGE, &format!("Host: {here}\r\n")), OK),
        (get(PAGE, &format!("Host: localhost:{port}\r\n")), OK),
        (get(PAGE, "Host: evil.example\r\n"), NO),
        (get(PAGE, &format!("Host: {HOST}\r\n")), NO),
        (get(PAGE, ""), NO),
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
    assert_eq!(bare.outside_port(), None);
    let dir = state("none");
    let web = listen(Some(&dir));
    check(&web, &local_table(&web));
    // No second door, and no key kept.
    assert_eq!(web.outside_port(), None);
    assert_eq!(outside::kept_key(&dir), None);
    // Everything the outside address would bring is a wrong host, as ever.
    let through = format!(
        "Host: {HOST}\r\nOrigin: {ORIGIN}\r\nTailscale-User-Login: {LOGIN}\r\n{}",
        ws_headers(&web.key())
    );
    assert_eq!(raw(web.port, &get("/ws", &through)), NO);
    assert_eq!(raw(web.port, &get(PAGE, &through)), NO);
    // A proxy's headers on a request to the listener's own name: no matter, as today.
    let here = format!("Host: 127.0.0.1:{}\r\n", web.port);
    let forwarded = format!("{here}X-Forwarded-Host: {HOST}\r\nX-Forwarded-For: 10.0.0.9\r\n");
    assert_eq!(raw(web.port, &get(PAGE, &forwarded)), OK);
    let wrong = answer(web.port, &get(PAGE, "Host: evil.example\r\n"));
    assert!(wrong.ends_with("wrong host") && !wrong.contains("X-Remora"));
}

#[test]
fn with_an_address_remoras_own_door_answers_as_before() {
    let dir = state("local-same");
    set(&dir);
    let web = listen(Some(&dir));
    check(&web, &local_table(&web));
}

/// The headers only a proxy sets, each alone.
const PROXY: [&str; 5] = [
    "Tailscale-User-Login: me@example.com",
    "Tailscale-Funnel-Request: ?1",
    "X-Forwarded-For: 10.0.0.9",
    "X-Forwarded-Host: box.example.ts.net",
    "X-Forwarded-Proto: https",
];

#[test]
fn with_an_address_a_proxys_header_at_remoras_own_door_is_refused() {
    // A Serve pointed at the wrong port: what it hands on carries its headers.
    let dir = state("local-proxy");
    set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let here = format!("127.0.0.1:{}", web.port);
    let origin = format!("Origin: http://{here}\r\n");
    for header in PROXY {
        let h = format!("{header}\r\n");
        let page = get(PAGE, &format!("Host: {here}\r\n{h}"));
        assert_eq!(raw(web.port, &page), NO, "{header}");
        let ws = get(
            "/ws",
            &format!("Host: {here}\r\n{origin}{h}{}", ws_headers(&key)),
        );
        assert_eq!(raw(web.port, &ws), NO, "{header}");
        assert_eq!(raw(web.port, &ctl_post(&here, &key, &h)), NO, "{header}");
        // Refused as from outside: marked, and saying nothing of why.
        let refused = answer(web.port, &page);
        assert!(refused.contains("X-Remora: refused"), "{refused}");
        assert!(refused.ends_with("\r\n\r\nrefused"), "{refused}");
    }
}

/// The headers of a request that comes by the outside door, as Serve sends it.
fn through(login: &str) -> String {
    format!("Host: {HOST}\r\nTailscale-User-Login: {login}\r\n")
}

#[test]
fn by_the_outside_door_only_its_host_origin_login_and_the_key_get_in() {
    let dir = state("through");
    let door = set(&dir);
    let web = listen(Some(&dir));
    assert_eq!(web.outside_port(), Some(door));
    let key = web.key();
    let ws = |headers: String| raw(door, &get("/ws", &headers));
    let page = |headers: String| raw(door, &get(PAGE, &headers));
    let origin = format!("Origin: {ORIGIN}\r\n");
    // The way in: the page, and the view with its key.
    assert_eq!(page(through(LOGIN)), OK);
    assert_eq!(
        ws(format!("{}{origin}{}", through(LOGIN), ws_headers(&key))),
        UP
    );
    // The name in any case, with https's own port or without.
    for host in ["BOX.Example.ts.net", "box.example.ts.net:443"] {
        let h = format!("Host: {host}\r\nTailscale-User-Login: {LOGIN}\r\n");
        assert_eq!(page(h), OK, "{host}");
    }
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
    // A foreign Origin, the listener's own, plain http, a lookalike, none, or two.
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
    // A foreign Host, the address said twice, or none.
    assert_eq!(
        page(format!(
            "Host: evil.example\r\nTailscale-User-Login: {LOGIN}\r\n"
        )),
        NO
    );
    assert_eq!(page(format!("{}Host: {HOST}\r\n", through(LOGIN))), NO);
    assert_eq!(page(format!("Tailscale-User-Login: {LOGIN}\r\n")), NO);
    // Every refusal is marked and says nothing of why.
    let refused = answer(door, &get(PAGE, &through("you@example.com")));
    assert!(refused.contains("X-Remora: refused"), "{refused}");
    assert!(refused.ends_with("\r\n\r\nrefused"), "{refused}");
}

#[test]
fn by_the_outside_door_a_local_host_gets_nothing_even_with_the_key() {
    // A client may send any Host through Serve: the door decides, not the Host.
    let dir = state("local-host");
    let door = set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    for here in [
        format!("127.0.0.1:{}", web.port),
        format!("localhost:{}", web.port),
    ] {
        let with = format!("Host: {here}\r\nTailscale-User-Login: {LOGIN}\r\n");
        assert_eq!(raw(door, &get(PAGE, &with)), NO, "{here}");
        let ws = format!("{with}Origin: http://{here}\r\n{}", ws_headers(&key));
        assert_eq!(raw(door, &get("/ws", &ws)), NO, "{here}");
        let login = format!("Tailscale-User-Login: {LOGIN}\r\n");
        assert_eq!(raw(door, &ctl_post(&here, &key, &login)), NO, "{here}");
        assert_eq!(raw(door, &ctl_post(&here, &key, "")), NO, "{here}");
    }
}

#[test]
fn a_request_marked_as_public_is_refused_whatever_the_mark_says() {
    let dir = state("funnel");
    let door = set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    for mark in ["?1", "?0", "0", "false", ""] {
        let marked = format!("{}Tailscale-Funnel-Request: {mark}\r\n", through(LOGIN));
        assert_eq!(raw(door, &get(PAGE, &marked)), NO, "{mark}");
        let ws = format!("{marked}Origin: {ORIGIN}\r\n{}", ws_headers(&key));
        assert_eq!(raw(door, &get("/ws", &ws)), NO, "{mark}");
    }
}

#[test]
fn ctl_is_refused_by_the_outside_door_even_with_the_key() {
    let dir = state("ctl");
    let door = set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let with_login = format!("Tailscale-User-Login: {LOGIN}\r\n");
    assert_eq!(raw(door, &ctl_post(HOST, &key, &with_login)), NO);
    assert_eq!(raw(door, &ctl_post(HOST, &key, "")), NO);
    // At remora's own door it still works.
    let here = format!("127.0.0.1:{}", web.port);
    assert_eq!(raw(web.port, &ctl_post(&here, &key, "")), OK);
}

#[test]
fn forwarded_headers_decide_nothing_by_the_outside_door() {
    let dir = state("forwarded");
    let door = set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let forwarded = format!(
        "X-Forwarded-Host: {HOST}\r\nX-Forwarded-Proto: https\r\nX-Forwarded-For: 127.0.0.1\r\n"
    );
    // They do not make a foreign Host the address.
    let foreign = format!("Host: evil.example\r\nTailscale-User-Login: {LOGIN}\r\n{forwarded}");
    assert_eq!(raw(door, &get(PAGE, &foreign)), NO);
    // Nor stand in for the Origin.
    let ws = format!(
        "{}X-Forwarded-Host: {HOST}\r\n{}",
        through(LOGIN),
        ws_headers(&key)
    );
    assert_eq!(raw(door, &get("/ws", &ws)), NO);
    // Serve's own X-Forwarded-For takes nothing away either.
    let served = format!("{}X-Forwarded-For: 10.0.0.9\r\n", through(LOGIN));
    assert_eq!(raw(door, &get(PAGE, &served)), OK);
}

#[test]
fn the_login_is_on_top_of_the_key_never_instead() {
    // A program on this machine can send the login header itself.
    let dir = state("forged");
    let door = set(&dir);
    let _web = listen(Some(&dir));
    let forged = format!(
        "{}Origin: {ORIGIN}\r\n{}",
        through(LOGIN),
        ws_headers("forged")
    );
    assert_eq!(raw(door, &get("/ws", &forged)), NO);
}

#[test]
fn the_key_is_kept_while_an_address_is_set_and_goes_with_it() {
    let dir = state("kept");
    set(&dir);
    let first = listen(Some(&dir)).key();
    // Another run with the setting: the same key, so a bookmark goes on working.
    set(&dir);
    assert_eq!(listen(Some(&dir)).key(), first);
    assert_eq!(outside::kept_key(&dir).as_deref(), Some(first.as_str()));
    // The setting taken away: the key goes with it, and the next run makes a new one.
    assert!(outside::remove(&dir).is_empty());
    let after = listen(Some(&dir)).key();
    assert_ne!(after, first);
    assert_eq!(outside::kept_key(&dir), None);
    // Set again: the key of that run is kept from then on.
    set(&dir);
    let again = listen(Some(&dir)).key();
    set(&dir);
    assert_eq!(listen(Some(&dir)).key(), again);
}

#[test]
fn a_taken_outside_port_leaves_the_address_off_and_all_here_working() {
    let dir = state("taken");
    let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    set_as(&dir, ORIGIN, LOGIN, port);
    let web = listen(Some(&dir));
    assert_eq!(web.outside_port(), None);
    let why = web.shut().expect("said why");
    assert!(why.contains(&port.to_string()), "{why}");
    // Here, all works.
    check(&web, &local_table(&web));
    let key = web.key();
    let off = server::ctl_request(web.port, &key, &json!({"cmd": "link", "outside": true}));
    assert!(off.unwrap_err().contains("off"));
    let said = server::ctl_request(web.port, &key, &json!({"cmd": "outside"})).unwrap();
    assert!(said["said"].as_str().unwrap().contains("off"), "{said}");
    // Free again: the next try opens it, on that port and no other.
    drop(taken);
    let said = server::ctl_request(web.port, &key, &json!({"cmd": "outside"})).unwrap();
    assert!(said["said"].as_str().unwrap().contains(LOGIN), "{said}");
    assert!(!said["said"].as_str().unwrap().contains("#k="), "{said}");
    assert_eq!(web.outside_port(), Some(port));
    assert_eq!(raw(port, &get(PAGE, &through(LOGIN))), OK);
}

/// A browser view's socket, opened by `port` (a door or the proxy) with this Host,
/// Origin and key.
fn view(port: u16, host: &str, origin: &str, key: &str) -> Result<View, String> {
    use tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://{host}/ws").into_client_request().unwrap();
    let headers = request.headers_mut();
    headers.insert("Origin", origin.parse().unwrap());
    headers.insert("Sec-WebSocket-Protocol", key.parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    tungstenite::client(request, Patient(stream))
        .map(|(ws, _)| ws)
        .map_err(|e| e.to_string())
}

/// Reads until the board's list comes, or the connection ends.
fn board(ws: &mut View) -> Option<serde_json::Value> {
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

/// Whether the connection ends (remora closed it) within a few seconds. A read that
/// only times out is a connection that holds.
fn cut_off(ws: &mut View) -> bool {
    match how_cut_off(ws) {
        Some(how) => {
            eprintln!("cut off: {how}");
            true
        }
        None => false,
    }
}

/// How a view ended within 5 s, if it did: a close frame (remora cut it: `current()` said
/// no), the stream ending without one (remora returned on an error), or the error this
/// side saw.
fn how_cut_off(ws: &mut View) -> Option<String> {
    use tungstenite::Error;
    let _ = ws
        .get_mut()
        .0
        .set_read_timeout(Some(Duration::from_millis(300)));
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        match ws.read() {
            Ok(tungstenite::Message::Close(c)) => return Some(format!("a close frame: {c:?}")),
            Err(Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(
                e @ (Error::ConnectionClosed
                | Error::Protocol(
                    tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
                )),
            ) => return Some(format!("the stream ended without a close: {e:?}")),
            Err(e) => return Some(format!("an error here: {e:?}")),
            Ok(_) => {}
        }
    }
    None
}

/// A view at remora's own door.
fn local_view(web: &Web, key: &str) -> Result<View, String> {
    let here = format!("127.0.0.1:{}", web.port);
    view(web.port, &here, &format!("http://{here}"), key)
}

/// A view by the outside door, through a proxy that sets the login.
fn outside_view(door: u16, key: &str) -> View {
    let serve = proxy(door, "Tailscale-User-Login: me@example.com\r\n");
    view(serve, HOST, ORIGIN, key).unwrap()
}

#[test]
fn a_new_key_cuts_off_the_views_open_now_and_refuses_the_old_link() {
    let dir = state("new-key");
    let door = set(&dir);
    let web = listen(Some(&dir));
    let old = web.key();
    let mut here = local_view(&web, &old).unwrap();
    let mut there = outside_view(door, &old);
    assert!(board(&mut here).is_some() && board(&mut there).is_some());
    let said = server::ctl_request(web.port, &old, &json!({"cmd": "new-key"})).unwrap();
    let said = said["said"].as_str().unwrap().to_string();
    assert!(said.contains("cut off") && !said.contains("#k="), "{said}");
    assert!(cut_off(&mut here) && cut_off(&mut there));
    let new = web.key();
    assert_ne!(new, old);
    assert!(local_view(&web, &old).is_err());
    assert!(local_view(&web, &new).is_ok());
    // Kept, so the next run has it.
    assert_eq!(outside::kept_key(&dir), Some(new));
}

#[test]
fn a_changed_address_or_login_cuts_off_the_views_that_came_in_by_it() {
    let dir = state("changed");
    let door = set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let mut here = local_view(&web, &key).unwrap();
    assert!(board(&mut here).is_some());
    // Another login on the same address and door.
    let mut there = outside_view(door, &key);
    assert!(board(&mut there).is_some());
    set_as(&dir, ORIGIN, "you@example.com", door);
    server::ctl_request(web.port, &key, &json!({"cmd": "outside"})).unwrap();
    assert!(cut_off(&mut there));
    // The old login gets in no more; the key is the same.
    let serve = proxy(door, "Tailscale-User-Login: me@example.com\r\n");
    assert!(view(serve, HOST, ORIGIN, &key).is_err());
    assert_eq!(web.key(), key);
    // Another address.
    let other = proxy(door, "Tailscale-User-Login: you@example.com\r\n");
    let mut again = view(other, HOST, ORIGIN, &key).unwrap();
    assert!(board(&mut again).is_some());
    set_as(
        &dir,
        "https://other.example.ts.net",
        "you@example.com",
        door,
    );
    server::ctl_request(web.port, &key, &json!({"cmd": "outside"})).unwrap();
    assert_eq!(web.key(), key, "the key moved: renew_key ran");
    assert!(cut_off(&mut again));
    // The view here goes on: it did not come in by that door.
    let how = how_cut_off(&mut here);
    assert!(how.is_none(), "the view here ended: {how:?}");
}

#[test]
fn taking_the_address_away_shuts_the_door_and_cuts_every_view_off() {
    let dir = state("taken-away");
    let door = set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let mut here = local_view(&web, &key).unwrap();
    let mut there = outside_view(door, &key);
    assert!(board(&mut here).is_some() && board(&mut there).is_some());
    assert!(outside::remove(&dir).is_empty());
    let said = server::ctl_request(web.port, &key, &json!({"cmd": "outside"})).unwrap();
    assert!(
        said["said"]
            .as_str()
            .unwrap()
            .contains("no outside address"),
        "{said}"
    );
    assert!(cut_off(&mut here) && cut_off(&mut there));
    assert_ne!(web.key(), key);
    assert_eq!(outside::kept_key(&dir), None);
    assert_eq!(web.outside(), None);
    assert_eq!(web.outside_port(), None);
    // The door's port is free again: nothing of remora's listens there.
    std::thread::sleep(Duration::from_millis(200));
    assert!(TcpListener::bind(("127.0.0.1", door)).is_ok());
}

/// A stand-in for Tailscale Serve on its own port: each connection is handed on to
/// `to` with the client's Host kept, any `Tailscale-*` header of the client dropped and
/// its own added, then bytes both ways.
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
                lines.push("X-Forwarded-For: 10.0.0.9");
                let head = format!("{}\r\n\r\n", lines.join("\r\n"));
                let Ok(mut remora) = TcpStream::connect(("127.0.0.1", to)) else {
                    return;
                };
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
    let door = set(&dir);
    let web = listen(Some(&dir));
    let key = web.key();
    let serve = proxy(door, "Tailscale-User-Login: me@example.com\r\n");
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
    let other = proxy(door, "Tailscale-User-Login: you@example.com\r\n");
    assert!(view(other, HOST, ORIGIN, &key).is_err());
    let funnel = proxy(
        door,
        "Tailscale-User-Login: me@example.com\r\nTailscale-Funnel-Request: ?1\r\n",
    );
    assert!(view(funnel, HOST, ORIGIN, &key).is_err());
    assert!(view(serve, HOST, "https://evil.example", &key).is_err());
    assert!(view(serve, HOST, ORIGIN, "old").is_err());
    // A local Host through the proxy, as a client may send: refused.
    let here = format!("127.0.0.1:{}", web.port);
    assert!(view(serve, &here, &format!("http://{here}"), &key).is_err());
    // A proxy that names no login: refused.
    let bare = proxy(door, "");
    assert!(view(bare, HOST, ORIGIN, &key).is_err());
    // The same proxy pointed at remora's own door by mistake: refused, for its headers.
    let wrong = proxy(web.port, "Tailscale-User-Login: me@example.com\r\n");
    assert!(view(wrong, &here, &format!("http://{here}"), &key).is_err());
}

#[test]
fn a_new_key_is_kept_even_when_ctl_cannot_find_it() {
    let dir = state("renew-register");
    set(&dir);
    let web = listen(Some(&dir));
    web.register().unwrap();
    // The note for `remora ctl` can no longer be written: held open by another program
    // that lets it be read, not replaced.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let old = web.key();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.join("instance.json"))
            .unwrap();
        let e = web.renew_key().unwrap_err();
        assert!(e.contains("instance.json"), "{e}");
        // The old key is gone from where a restart would find it; the new one is there.
        assert_ne!(web.key(), old);
        assert_eq!(outside::kept_key(&dir), Some(web.key()));
        drop(held);
    }
    // The kept key cannot be taken away: the error says what that means.
    let old = web.key();
    std::fs::remove_file(dir.join("web-key")).unwrap();
    std::fs::create_dir_all(dir.join("web-key").join("in-the-way")).unwrap();
    let e = web.renew_key().unwrap_err();
    assert!(e.contains("valid again after a restart"), "{e}");
    // Access is taken away all the same.
    assert_ne!(web.key(), old);
    assert!(local_view(&web, &old).is_err());
}

#[test]
fn a_remora_that_is_not_there_is_told_from_one_that_refused() {
    use server::Unanswered;
    // Port 0: nothing listens there, nor can anything else take it meanwhile, as it
    // could a port just let go of; a connection to it fails at once on every system.
    let none = server::ctl_reach(0, "k", &json!({"cmd": "list"}));
    assert_eq!(none.unwrap_err(), Unanswered::NotRunning);
    let web = listen(None);
    let refused = server::ctl_reach(web.port, "old", &json!({"cmd": "list"}));
    assert!(matches!(refused.unwrap_err(), Unanswered::Failed(_)));
}

/// `remora outside ARGS` with this state folder: what it printed, and whether it
/// succeeded.
fn outside_command(dir: &Path, args: &[&str]) -> (String, bool) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .arg("outside")
        .args(args)
        .env("REMORA_STATE_DIR", dir)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (text, out.status.success())
}

#[test]
fn remora_outside_says_what_the_running_remora_did_and_never_the_link() {
    let dir = state("command");
    let port = free_port().to_string();
    let set = [
        "https://box.example.ts.net",
        "--login",
        LOGIN,
        "--port",
        &port,
    ];
    // No remora running: written, for the next start; `off` says so too.
    let (said, ok) = outside_command(&dir, &set);
    assert!(ok && said.contains("no remora is running"), "{said}");
    let (said, ok) = outside_command(&dir, &[]);
    assert!(ok && said.contains("no remora is running"), "{said}");
    let (said, ok) = outside_command(&dir, &["off"]);
    assert!(
        ok && said.contains("next start") && !said.contains("set;"),
        "{said}"
    );
    // A running remora takes it, and says where it stands.
    let web = listen(Some(&dir));
    web.register().unwrap();
    let (said, ok) = outside_command(&dir, &set);
    assert!(ok && said.contains(&format!("127.0.0.1:{port}")), "{said}");
    assert_eq!(web.outside_port(), Some(port.parse().unwrap()));
    let (said, ok) = outside_command(&dir, &[]);
    assert!(ok && said.contains("lets me@example.com in"), "{said}");
    assert!(!said.contains("#k="), "{said}");
    // A running remora that does not take it: a failure, and the door may be open.
    let note = json!({ "port": web.port, "key": "old", "pid": 1 }).to_string();
    std::fs::write(dir.join("instance.json"), note).unwrap();
    let (said, ok) = outside_command(&dir, &["off"]);
    assert!(!ok && said.contains("may still be open"), "{said}");
    assert_eq!(web.outside_port(), Some(port.parse().unwrap()));
}

#[test]
fn off_shuts_the_running_door_even_when_a_file_cannot_be_removed() {
    let dir = state("off-left");
    let door = set(&dir);
    let web = listen(Some(&dir));
    web.register().unwrap();
    let key = web.key();
    let mut here = local_view(&web, &key).unwrap();
    let mut there = outside_view(door, &key);
    assert!(board(&mut here).is_some() && board(&mut there).is_some());
    // The kept key cannot be removed: a folder with something in it stands in its place.
    std::fs::remove_file(dir.join("web-key")).unwrap();
    std::fs::create_dir_all(dir.join("web-key").join("in-the-way")).unwrap();
    let (said, ok) = outside_command(&dir, &["off"]);
    // A failure, which says what is left, and that the door is shut all the same.
    assert!(!ok, "{said}");
    assert!(
        said.contains("door is shut") && said.contains("web-key"),
        "{said}"
    );
    assert!(said.contains("valid again after a restart"), "{said}");
    // And so it is: no address, a new key, every view cut off, the port free.
    assert_eq!(web.outside(), None);
    assert_eq!(web.outside_port(), None);
    assert_ne!(web.key(), key);
    assert!(cut_off(&mut here) && cut_off(&mut there));
    std::thread::sleep(Duration::from_millis(200));
    assert!(TcpListener::bind(("127.0.0.1", door)).is_ok());
    // The setting is gone, so no start opens the door again.
    assert_eq!(outside::load(&dir).unwrap(), None);
    // Without a remora running, the same: what is left is said, and is a failure.
    web.unregister();
    let (said, ok) = outside_command(&dir, &["off"]);
    assert!(!ok && said.contains("web-key"), "{said}");
}

#[test]
fn while_an_address_is_set_only_ctl_link_gives_the_key_out() {
    let dir = state("no-links");
    set(&dir);
    let web = listen(Some(&dir));
    web.register().unwrap();
    let key = web.key();
    let command: Vec<&str> = if cfg!(windows) {
        vec!["cmd.exe", "/c", "ping -n 20 127.0.0.1 > nul"]
    } else {
        vec!["sleep", "20"]
    };
    let ctl = |body: serde_json::Value| server::ctl_request(web.port, &key, &body).unwrap();
    let cwd = std::env::temp_dir();
    let new = ctl(json!({"cmd": "new", "cwd": cwd, "command": command}));
    assert!(new["id"].is_u64() && new["link"].is_null(), "{new}");
    let list = ctl(json!({"cmd": "list"}));
    assert!(!list.to_string().contains("#k="), "{list}");
    // As printed: the id alone, and a list without links.
    let ran = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
            .args(args)
            .env("REMORA_STATE_DIR", &dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let id = new["id"].to_string();
    let mut args = vec!["ctl", "new", "--"];
    args.extend(&command);
    let printed = ran(&args);
    assert!(
        !printed.contains("#k=") && !printed.trim().is_empty(),
        "{printed}"
    );
    let printed = ran(&["ctl", "list", "--json"]);
    assert!(!printed.contains("#k="), "{printed}");
    // `ctl link` stays the one that does.
    assert!(ran(&["ctl", "link", &id]).contains(&format!("#k={key}&s={id}")));
    for id in [
        new["id"].as_u64().unwrap(),
        printed_id(&ran(&["ctl", "list"])),
    ] {
        let _ = server::ctl_request(web.port, &key, &json!({"cmd": "close", "id": id}));
    }
}

/// The last session id in what `remora ctl list` printed.
fn printed_id(list: &str) -> u64 {
    list.lines()
        .filter_map(|l| l.split_whitespace().next()?.parse().ok())
        .max()
        .unwrap_or(0)
}

#[test]
fn a_kept_key_that_others_may_read_is_replaced_at_the_start() {
    let dir = state("loose-key");
    set(&dir);
    let first = listen(Some(&dir)).key();
    assert_eq!(outside::kept_key(&dir), Some(first.clone()));
    // Loosened while remora was down: everyone may read it.
    let file = dir.join("web-key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    {
        // Through icacls here, the test's own tool: everyone (`*S-1-1-0`) may read.
        let icacls = std::env::var_os("SystemRoot").unwrap();
        let icacls = std::path::Path::new(&icacls)
            .join("System32")
            .join("icacls.exe");
        let out = std::process::Command::new(icacls)
            .arg(&file)
            .args(["/grant", "*S-1-1-0:R"])
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    assert!(matches!(
        outside::read_kept_key(&dir),
        Err(outside::Unkept::Shared(_))
    ));
    let second = listen(Some(&dir)).key();
    assert_ne!(second, first);
    // The new one is kept, and is the user's alone.
    assert_eq!(outside::read_kept_key(&dir), Ok(Some(second)));
}

#[test]
fn a_remora_that_holds_the_folder_but_is_not_reached_is_never_called_not_running() {
    let dir = state("unreached");
    let door = set(&dir);
    let _lock = server::lock_state_in(&dir).unwrap();
    let web = listen(Some(&dir));
    web.register().unwrap();
    let key = web.key();
    let mut there = outside_view(door, &key);
    assert!(board(&mut there).is_some());
    // Its note for `remora ctl` is gone: it cannot be reached, but it runs.
    std::fs::remove_file(dir.join("instance.json")).unwrap();
    for args in [
        vec![
            "https://box.example.ts.net",
            "--login",
            "you@example.com",
            "--port",
            &door.to_string(),
        ],
        vec!["off"],
    ] {
        let (said, ok) = outside_command(&dir, &args);
        assert!(!ok, "{said}");
        assert!(!said.contains("no remora is running"), "{said}");
        assert!(
            said.contains("could not be reached") && said.contains("may still be open"),
            "{said}"
        );
    }
    // And so it is: the door is still open, the view still live, as the command said.
    assert_eq!(web.outside_port(), Some(door));
    let how = how_cut_off(&mut there);
    assert!(how.is_none(), "the view ended: {how:?}");
    // `off` took the setting away all the same, so a restart shuts the door.
    assert_eq!(outside::load(&dir).unwrap(), None);
}

#[test]
fn a_view_cut_off_while_remora_waited_on_it_types_nothing_more() {
    let web = listen(None);
    let key = web.key();
    let ctl = |key: &str, body: serde_json::Value| server::ctl_request(web.port, key, &body);
    // A terminal that prints a great deal, and a view that stops reading: remora waits
    // in its write to that view.
    let flood: Vec<&str> = if cfg!(windows) {
        vec!["cmd.exe", "/c", "for /L %i in (1,1,400000) do @echo 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"]
    } else {
        vec![
            "sh",
            "-c",
            "yes 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef | head -n 400000",
        ]
    };
    let mut ws = local_view(&web, &key).unwrap();
    assert!(board(&mut ws).is_some());
    let cwd = std::env::temp_dir();
    ctl(&key, json!({"cmd": "new", "cwd": cwd, "command": flood})).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    // Access is taken away, the view, not knowing, asks for a new terminal, then reads
    // on. (Sent before the new key, it may be read and acted on in time: rightly so.)
    web.renew_key().unwrap();
    let _ = ws.send(tungstenite::Message::text("new 0"));
    let key = web.key();
    let _ = ws
        .get_mut()
        .0
        .set_read_timeout(Some(Duration::from_millis(500)));
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < until && ws.read().is_ok() {}
    std::thread::sleep(Duration::from_millis(500));
    let list = ctl(&key, json!({"cmd": "list"})).unwrap();
    let sessions = list["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1, "{list}");
    for s in sessions {
        let _ = ctl(&key, json!({"cmd": "close", "id": s["id"]}));
    }
}

#[test]
fn a_door_shut_because_ctls_key_is_not_private_cuts_its_views() {
    let dir = state("shut-private");
    let door = set(&dir);
    let web = listen(Some(&dir));
    web.register().unwrap();
    let key = web.key();
    let mut there = outside_view(door, &key);
    let mut here = local_view(&web, &key).unwrap();
    assert!(board(&mut there).is_some() && board(&mut here).is_some());
    // The note for `ctl` cannot be made again: a folder stands where it goes.
    std::fs::remove_file(dir.join("instance.json")).unwrap();
    std::fs::create_dir_all(dir.join("instance.json").join("in-the-way")).unwrap();
    assert!(web.register().is_err());
    assert_eq!(web.outside_port(), None);
    assert!(web.shut().unwrap().contains("not yours alone"));
    // The outside view goes with the door; the one on the box stays.
    assert!(cut_off(&mut there));
    let how = how_cut_off(&mut here);
    assert!(how.is_none(), "the view ended: {how:?}");
}

#[test]
fn a_kept_key_held_by_another_program_for_a_moment_is_still_used() {
    let dir = state("held-key");
    set(&dir);
    let first = listen(Some(&dir)).key();
    let file = dir.join("web-key");
    // Another program holds it, so that it cannot be opened, and lets go after a moment.
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap()
    };
    #[cfg(unix)]
    let held = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        file.clone()
    };
    assert!(matches!(
        outside::read_kept_key(&dir),
        Err(outside::Unkept::Unreadable(_))
    ));
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        #[cfg(windows)]
        drop(held);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    });
    // The start waits for it, and the links with it go on working.
    assert_eq!(listen(Some(&dir)).key(), first);
    letting_go.join().unwrap();
}

#[test]
fn close_lets_go_of_both_ports_before_it_returns() {
    // A restart starts the next remora once this one closed: it asks for the same
    // ports, and finds them taken if they are only freed when this process ends (#172).
    let dir = state("close");
    let door = set(&dir);
    let web = listen(Some(&dir));
    assert_eq!(web.outside_port(), Some(door));
    let here = web.port;
    web.close();
    assert_eq!(web.outside_port(), None);
    for port in [here, door] {
        let again = TcpListener::bind(("127.0.0.1", port));
        assert!(again.is_ok(), "port {port} still taken: {again:?}");
    }
}
