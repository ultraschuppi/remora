//! The local listener: serves the browser build of the renderer, streams all sessions to it
//! over a WebSocket, and takes commands from `remora ctl`.
//!
//! Both can act on terminals, so the listener is fenced: it binds 127.0.0.1 only, the Host
//! header must name it, and every request must carry the key. A browser gets the key in
//! the link's fragment and sends it as the WebSocket subprotocol, with an Origin that
//! names the listener. The command line reads the key from a file only this user can read
//! and sends it in a header; a request with any Origin is refused there, so no web page
//! can use it.
//!
//! While an outside address is set (`outside.rs`), a second listener, on 127.0.0.1 too,
//! is the door for requests from outside, with checks of its own and no `ctl`. Which
//! door a request came in by is the listener's to say (`Door`), never the request's.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tungstenite::protocol::Role;
use tungstenite::{Message, WebSocket};

use serde_json::{json, Value};

use crate::hub::{Hub, Request as Ask};
use crate::outside::Outside;
use crate::session::{Msg, Session};

/// A conversation id that `claude --resume` may get: never an option of its own, never
/// a path.
fn session_id_ok(id: &str) -> bool {
    (1..=100).contains(&id.len())
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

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

/// Which listener a request came in by. The listener says so; the request never does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    /// remora's own port: the browser view here, `remora ctl`, an `ssh -L` to it.
    Local,
    /// The outside door (`outside.rs`): whatever comes in there came from outside.
    Outside,
}

/// The outside door while it is open.
struct OpenDoor {
    /// The port the setting asked for, which it listens on.
    port: u16,
    stop: Arc<AtomicBool>,
    /// Ends once its listener is closed.
    ended: std::sync::mpsc::Receiver<()>,
}

/// The listener for this computer, until `Web::close`.
struct Listening {
    stop: Arc<AtomicBool>,
    /// Ends once the listener is closed.
    ended: std::sync::mpsc::Receiver<()>,
}

/// How long `Web::close` waits for a listener to let go of its port.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// The running listener: where it is and the key its links carry.
pub struct Web {
    pub port: u16,
    key: Mutex<String>,
    /// Counts new keys: a view opened before the last one is cut off (#163).
    generation: AtomicU64,
    /// Counts changes of the outside address: a view that came in by the outside door
    /// before the last one is cut off.
    outside_generation: AtomicU64,
    /// The one outside address, if one is set (`outside.rs`).
    outside: Mutex<Option<Outside>>,
    /// The listener on `port`, until it is closed.
    listening: Mutex<Option<Listening>>,
    /// The outside door, open while an address is set and nothing stood in its way.
    door: Mutex<Option<OpenDoor>>,
    /// Why the outside door is shut although an address is set.
    shut: Mutex<Option<String>>,
    /// The state folder the setting and the kept key are in; none for a scenario or a
    /// test, which never read the user's.
    state: Option<PathBuf>,
    hub: Arc<Hub>,
    me: Weak<Web>,
    /// Tells this run apart from the one before a restart: session numbers start again,
    /// so a browser view that comes back must not take them for the old ones (#163).
    instance: String,
}

impl Web {
    /// The link that opens the browser view on one session.
    pub fn link(&self, session_id: u32) -> String {
        format!("{}&s={session_id}", self.overview_link())
    }

    /// The link to put in an answer other than `ctl link`'s: none while an address is
    /// set. Then the key is kept for months, and agents run these commands: what they
    /// print stays in their transcripts and shows in every view.
    pub fn link_to_show(&self, session_id: u32) -> Option<String> {
        match self.outside() {
            Some(_) => None,
            None => Some(self.link(session_id)),
        }
    }

    /// The link that opens the browser view on the overview.
    pub fn overview_link(&self) -> String {
        format!("http://127.0.0.1:{}/#k={}", self.port, self.key())
    }

    /// The link through the outside address, while its door is open.
    pub fn outside_link(&self) -> Option<String> {
        self.outside_port()?;
        self.outside().map(|o| o.link(&self.key()))
    }

    /// Whether the browser view's files are there to serve (`cargo xtask web`).
    pub fn built(&self) -> bool {
        dist().join("remora.js").is_file()
    }

    pub fn key(&self) -> String {
        self.key.lock().unwrap().clone()
    }

    pub fn outside(&self) -> Option<Outside> {
        self.outside.lock().unwrap().clone()
    }

    /// The port of the outside door, while it is open.
    pub fn outside_port(&self) -> Option<u16> {
        self.door.lock().unwrap().as_ref().map(|d| d.port)
    }

    /// Why the outside door is shut although an address is set.
    pub fn shut(&self) -> Option<String> {
        self.shut.lock().unwrap().clone()
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    fn outside_generation(&self) -> u64 {
        self.outside_generation.load(Ordering::SeqCst)
    }

    /// A new key in place of the old one (`remora ctl new-key`): every view open now is
    /// cut off, and a link with the old key is refused from here on. Kept while an
    /// outside address is set.
    pub fn renew_key(&self) -> Result<(), String> {
        let was = (self.port, self.key());
        let key = new_key()?;
        // Access goes first: from here the old key opens nothing, and its views are cut
        // off, whatever fails after.
        *self.key.lock().unwrap() = key.clone();
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.outside_generation.fetch_add(1, Ordering::SeqCst);
        let mut trouble = Vec::new();
        // Then the kept key: the old one gone from the state folder before anything else,
        // so that no restart brings it back.
        if let Some(dir) = &self.state {
            match crate::outside::forget_key(dir) {
                Err(e) => trouble.push(format!(
                    "{e}: the old key is valid again after a restart until that file is gone"
                )),
                Ok(()) if self.outside().is_some() => {
                    if let Err(e) = crate::outside::keep_key(dir, &key) {
                        trouble.push(format!(
                            "the new key is not kept, links end with this run: {e}"
                        ));
                    }
                }
                Ok(()) => {}
            }
        }
        // `remora ctl` finds the new key where it found the old one.
        if self.registered_here().is_ok_and(|r| r == was) {
            if let Err(e) = self.register() {
                trouble.push(e);
            }
        }
        match trouble.is_empty() {
            true => Ok(()),
            false => Err(trouble.join("; ")),
        }
    }

    /// `remora outside off`: access first, then the files. The address goes and the views
    /// that came in by it are cut off, the door shuts and a new key cuts off every view,
    /// whatever the state folder allows after. Then the setting and the kept key are
    /// removed from it. Says what is left there.
    pub fn turn_off(&self) -> Vec<String> {
        *self.outside.lock().unwrap() = None;
        self.outside_generation.fetch_add(1, Ordering::SeqCst);
        self.shut_door(None);
        // The new key also takes the kept one away (`renew_key`).
        let mut left: Vec<String> = self.renew_key().err().into_iter().collect();
        if let Some(dir) = &self.state {
            left.extend(crate::outside::forget_setting(dir).err());
        }
        left
    }

    /// Takes the outside setting from the state folder again (`remora outside`). Taken
    /// away, the door shuts, the kept key goes and a new key cuts off every view.
    /// Changed, the views that came in by the outside door are cut off. Also says what
    /// went wrong on the way that leaves the address on: a key that is not kept.
    pub fn reload_outside(&self) -> Result<(Option<Outside>, Option<String>), String> {
        let dir = self
            .state
            .as_ref()
            .ok_or("this remora has no outside address")?;
        let now = crate::outside::load(dir)?;
        if now != self.outside() {
            // The views that came in by the old address or login: cut off before
            // anything here can fail. The address changes first, then the count, so a
            // request that reads the new count also reads the new address (`handle`).
            *self.outside.lock().unwrap() = now.clone();
            self.outside_generation.fetch_add(1, Ordering::SeqCst);
            if now.is_none() {
                self.shut_door(None);
                self.renew_key()?;
                return Ok((None, None));
            }
        }
        if now.is_none() {
            return Ok((None, None));
        }
        // Kept, as at a start; if it cannot be, the address still opens, and that is said.
        let mut warning = None;
        if crate::outside::kept_key(dir) != Some(self.key()) {
            if let Err(e) = crate::outside::keep_key(dir, &self.key()) {
                warning = Some(format!("the key is not kept, links end with this run: {e}"));
            }
        }
        // Open, moved to another port, or tried again after it could not open.
        self.open_door();
        Ok((now, warning))
    }

    /// Where this remora notes itself for `remora ctl`: in its state folder.
    fn instance_path(&self) -> Result<PathBuf, String> {
        match &self.state {
            Some(dir) => Ok(dir.join("instance.json")),
            None => instance_file(),
        }
    }

    /// Port and key noted there last.
    fn registered_here(&self) -> Result<(u16, String), String> {
        registered_at(&self.instance_path()?)
    }

    /// Opens the outside door on the port the setting names, if it is not open there
    /// yet. Never on another port: the proxy in front is pointed at exactly this one. If
    /// it cannot open, the address is off and remora says why; here, all goes on.
    fn open_door(&self) {
        let Some(outside) = self.outside() else {
            return;
        };
        if self.outside_port() == Some(outside.port) {
            return;
        }
        self.shut_door(None);
        // `instance.json` holds the key too: this user's alone while the door is open.
        if self
            .registered_here()
            .is_ok_and(|r| r == (self.port, self.key()))
        {
            if let Err(e) = self
                .instance_path()
                .and_then(|f| crate::outside::restrict(&f))
            {
                return self.shut_door(Some(format!("the key for ctl is not yours alone: {e}")));
            }
        }
        let listener = match bind(outside.port) {
            Ok(listener) => listener,
            Err(e) => {
                let why = format!("cannot listen on 127.0.0.1:{}: {e}", outside.port);
                return self.shut_door(Some(why));
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (me, until) = (self.me.clone(), stop.clone());
        let (ended_tx, ended) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            door_loop(listener, me, until);
            drop(ended_tx);
        });
        *self.door.lock().unwrap() = Some(OpenDoor {
            port: outside.port,
            stop,
            ended,
        });
    }

    /// Shuts the outside door, if it is open. With a reason, the address is still set
    /// but off, and remora says so.
    fn shut_door(&self, why: Option<String>) {
        let door = self.door.lock().unwrap().take();
        if let Some(door) = door {
            door.stop.store(true, Ordering::SeqCst);
            // Its port is free once this returns: the door listens on it no more.
            let _ = door.ended.recv_timeout(CLOSE_WAIT);
            // The views that came in by it go with it, whatever shut it.
            self.outside_generation.fetch_add(1, Ordering::SeqCst);
        }
        if let Some(why) = &why {
            eprintln!("remora: the outside address is off: {why}");
        }
        self.hub.set_outside_off(why.is_some());
        *self.shut.lock().unwrap() = why;
    }
}

/// The outside door's listener: until it is shut, every connection is handled as one
/// from outside. It polls, so that shutting it frees the port at once.
fn door_loop(listener: TcpListener, web: Weak<Web>, stop: Arc<AtomicBool>) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let Some(web) = web.upgrade() else {
                    return;
                };
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                std::thread::spawn(move || {
                    let hub = web.hub.clone();
                    let _ = handle(stream, &web, &hub, Door::Outside);
                });
            }
            Err(_) => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

/// The port remora listens on unless told otherwise. Chosen to be used by no other tool,
/// an earlier one with the same name included (it used 4791).
pub const DEFAULT_PORT: u16 = 47391;

/// Starts the listener on the port asked for, or on `DEFAULT_PORT` when none was asked
/// for. A port asked for that is taken is an error; when the default is taken, any free
/// port will do: `remora ctl` finds it in the state folder, and the link names it.
pub fn start_on(hub: Arc<Hub>, port: Option<u16>) -> Result<Arc<Web>, String> {
    start_on_in(hub, port, None)
}

/// As `start_on`, and with the outside address and the kept key of this state folder
/// (#163). Only remora's own run passes one: never a scenario or a test.
pub fn start_on_in(
    hub: Arc<Hub>,
    port: Option<u16>,
    state: Option<&std::path::Path>,
) -> Result<Arc<Web>, String> {
    match port {
        Some(port) => start_in(hub, port, state),
        None => start_in(hub.clone(), DEFAULT_PORT, state).or_else(|_| start_in(hub, 0, state)),
    }
}

/// Starts the listener for all sessions of the hub, on exactly this port (0: any).
pub fn start(hub: Arc<Hub>, port: u16) -> Result<Arc<Web>, String> {
    start_in(hub, port, None)
}

/// The outside address of the state folder and the key to start with: the kept one
/// while an address is set, else a new one, and no key left on disk.
fn outside_and_key(state: Option<&std::path::Path>) -> Result<(Option<Outside>, String), String> {
    let Some(dir) = state else {
        return Ok((None, new_key()?));
    };
    let outside = crate::outside::load(dir).unwrap_or_else(|e| {
        eprintln!("remora: no outside address: {e}");
        None
    });
    if outside.is_none() {
        if let Err(e) = crate::outside::forget_key(dir) {
            eprintln!("remora: a kept key is still there: {e}");
        }
        return Ok((None, new_key()?));
    }
    let kept = match kept_key_at_start(dir) {
        Ok(kept) => kept,
        // Not used: a new one, and that is said.
        Err(e) => {
            eprintln!("remora: the kept key is not used, {e}: a new key, old links are refused");
            let _ = crate::outside::forget_key(dir);
            None
        }
    };
    let key = match kept {
        Some(key) => key,
        None => {
            let key = new_key()?;
            if let Err(e) = crate::outside::keep_key(dir, &key) {
                eprintln!("remora: the key is not kept, links end with this run: {e}");
            }
            key
        }
    };
    Ok((outside, key))
}

/// The kept key at a start. One that cannot be read, as while another program holds
/// it, is tried again for 2 s before it is given up: links with it would all be dead.
/// One that others may read is given up at once.
fn kept_key_at_start(dir: &std::path::Path) -> Result<Option<String>, crate::outside::Unkept> {
    let until = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match crate::outside::read_kept_key(dir) {
            Err(crate::outside::Unkept::Unreadable(_)) if std::time::Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

/// How long a remora started by a restart waits for a port the one before still holds.
const PORT_WAIT: Duration = Duration::from_secs(5);

/// Listens on this port of 127.0.0.1 (0: any free one). A remora a restart started gives
/// a taken port a few seconds while it starts: the one before may not have let go of it
/// yet. Otherwise, and later, a taken port is an error at once (`remora outside`).
fn bind(port: u16) -> std::io::Result<TcpListener> {
    bind_until(port, RESTARTED_AT.get().map(|at| *at + PORT_WAIT))
}

/// The same, waiting for a taken port until `until`, if any.
fn bind_until(port: u16, until: Option<std::time::Instant>) -> std::io::Result<TcpListener> {
    loop {
        match TcpListener::bind(("127.0.0.1", port)) {
            Err(e)
                if e.kind() == std::io::ErrorKind::AddrInUse
                    && until.is_some_and(|u| std::time::Instant::now() < u) =>
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

/// Starts the listener on exactly this port, with the outside setting of `state`.
pub fn start_in(
    hub: Arc<Hub>,
    port: u16,
    state: Option<&std::path::Path>,
) -> Result<Arc<Web>, String> {
    let listener = bind(port).map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let (outside, key) = outside_and_key(state)?;
    let instance = new_key()?;
    let web = Arc::new_cyclic(|me| Web {
        port,
        key: Mutex::new(key),
        generation: AtomicU64::new(0),
        outside_generation: AtomicU64::new(0),
        outside: Mutex::new(outside),
        listening: Mutex::new(None),
        door: Mutex::new(None),
        shut: Mutex::new(None),
        state: state.map(PathBuf::from),
        hub: hub.clone(),
        me: me.clone(),
        instance,
    });
    let shared = web.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let (ended_tx, ended) = std::sync::mpsc::channel::<()>();
    *web.listening.lock().unwrap() = Some(Listening {
        stop: stop.clone(),
        ended,
    });
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            // `close` connects once to wake this: then it ends, and the port is free.
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream else {
                continue;
            };
            let hub = hub.clone();
            let web = shared.clone();
            std::thread::spawn(move || {
                let _ = handle(stream, &web, &hub, Door::Local);
            });
        }
        drop(listener);
        drop(ended_tx);
    });
    // With an address set, its door too; if it cannot open, all here still works.
    web.open_door();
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
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A socket that a signal does not interrupt. On Linux a read or write on a socket with
/// a timeout fails with `Interrupted` when a signal comes, even with SA_RESTART
/// (signal(7)); a test saw a view end so. This tries such a call again, for no longer
/// than the socket's own time limit from when the call began; past that it says
/// `TimedOut`, as the limit would have. `read_exact`, `write_all` and
/// `read_to_string` try again by themselves; a plain `read` and tungstenite do not.
pub struct Patient<S>(pub S);

/// How long a call on a socket may wait: none is no limit.
pub trait Limits {
    fn read_limit(&self) -> Option<Duration>;
    fn write_limit(&self) -> Option<Duration>;
}

impl Limits for TcpStream {
    fn read_limit(&self) -> Option<Duration> {
        self.read_timeout().ok().flatten()
    }
    fn write_limit(&self) -> Option<Duration> {
        self.write_timeout().ok().flatten()
    }
}

impl<T: Limits> Limits for &mut T {
    fn read_limit(&self) -> Option<Duration> {
        (**self).read_limit()
    }
    fn write_limit(&self) -> Option<Duration> {
        (**self).write_limit()
    }
}

/// What to do with a call that failed with `e`: try it again (none) when a signal
/// interrupted it and `limit` (asked only then) has not passed since `start`. Past that,
/// the time is up, as a timeout says it.
fn after(
    e: std::io::Error,
    start: std::time::Instant,
    limit: impl FnOnce() -> Option<Duration>,
) -> Option<std::io::Error> {
    if e.kind() != std::io::ErrorKind::Interrupted {
        return Some(e);
    }
    match limit() {
        Some(limit) if start.elapsed() >= limit => Some(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "interrupted, and its time was up",
        )),
        _ => None,
    }
}

impl<S: Read + Limits> Read for Patient<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let start = std::time::Instant::now();
        loop {
            match self.0.read(buf) {
                Err(e) => {
                    if let Some(e) = after(e, start, || self.0.read_limit()) {
                        return Err(e);
                    }
                }
                done => return done,
            }
        }
    }
}

impl<S: Write + Limits> Write for Patient<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let start = std::time::Instant::now();
        loop {
            match self.0.write(buf) {
                Err(e) => {
                    if let Some(e) = after(e, start, || self.0.write_limit()) {
                        return Err(e);
                    }
                }
                done => return done,
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let start = std::time::Instant::now();
        loop {
            match self.0.flush() {
                Err(e) => {
                    if let Some(e) = after(e, start, || self.0.write_limit()) {
                        return Err(e);
                    }
                }
                done => return done,
            }
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let stream = &mut Patient(stream);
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
    let method = first.next()?.to_string();
    let path = first.next()?.split('?').next()?.to_string();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let mut req = Request {
        method,
        path,
        headers,
        body: Vec::new(),
    };
    match req.method.as_str() {
        "GET" => {}
        "POST" => {
            let len: usize = req.header("content-length")?.parse().ok()?;
            if len > 65536 {
                return None;
            }
            req.body = vec![0; len];
            stream.read_exact(&mut req.body).ok()?;
        }
        _ => return None,
    }
    Some(req)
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

/// The value of a header the request carries exactly once; none when it is missing or
/// said more than once, which a proxy in front may have let through.
fn only<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    let mut values = req
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str());
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

/// Whether a request that came in by the outside door may go on (#163). It must name
/// the address as its Host, once; it must not be marked as come from the open internet
/// (Tailscale Funnel), whatever the mark says; and it must carry the one login let in,
/// once. The login comes on top of the key, never instead: a program on this machine
/// can send it too. `X-Forwarded-*` is never read.
fn outside_ok(req: &Request, outside: &Outside) -> bool {
    only(req, "host").is_some_and(|h| outside.is_host(h))
        && req.header("tailscale-funnel-request").is_none()
        && outside
            .login
            .as_ref()
            .is_none_or(|login| only(req, "tailscale-user-login") == Some(login.as_str()))
}

/// Headers only a proxy in front sets. At remora's own door, while an address is set,
/// any one of them refuses the request: a proxy pointed at the wrong port. They are
/// only ever a reason to refuse; nothing is granted for them.
const PROXY_HEADERS: [&str; 5] = [
    "tailscale-user-login",
    "tailscale-funnel-request",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
];

/// remora's own refusal of a request from outside: marked (`X-Remora: refused`), so the
/// page can tell it from the error of a proxy whose remora is gone, and saying nothing
/// of why.
fn refuse(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.write_all(
        b"HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: 7\r\n\
          Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Remora: refused\r\n\
          Connection: close\r\n\r\nrefused",
    )
}

fn handle(mut stream: TcpStream, web: &Web, hub: &Arc<Hub>, door: Door) -> std::io::Result<()> {
    // Read before the address, the login and the key: a change of any of them after
    // this moment cuts off what it lets in, even a view accepted under the old ones.
    let generation = web.generation();
    let outside_generation = web.outside_generation();
    let Some(req) = read_request(&mut stream) else {
        return respond(&mut stream, "400 Bad Request", "text/plain", b"bad request");
    };
    let port = web.port;
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    // The door decides where a request is from, never what it says about itself.
    let outside = match door {
        Door::Local => {
            if web.outside().is_some() && PROXY_HEADERS.iter().any(|h| req.header(h).is_some()) {
                return refuse(&mut stream);
            }
            let host_ok = req
                .header("host")
                .is_some_and(|h| hosts.iter().any(|x| x == h));
            if !host_ok {
                return respond(&mut stream, "403 Forbidden", "text/plain", b"wrong host");
            }
            None
        }
        Door::Outside => match web.outside() {
            Some(o) if outside_ok(&req, &o) => Some(o),
            _ => return refuse(&mut stream),
        },
    };

    if req.path == "/ctl" {
        // Never from outside, whatever the key: `remora ctl` runs here.
        if outside.is_some() {
            return refuse(&mut stream);
        }
        // The command line sends no Origin; a web page always does on a POST.
        let key_ok = req
            .header("x-remora-key")
            .is_some_and(|k| same(k, &web.key()));
        if req.method != "POST" || !key_ok || req.header("origin").is_some() {
            return respond(&mut stream, "403 Forbidden", "text/plain", b"refused");
        }
        let answer = serde_json::from_slice::<Value>(&req.body)
            .map_err(|_| "the request is not JSON".to_string())
            .and_then(|body| ctl(hub, web, &body));
        let (status, body) = match answer {
            Ok(value) => ("200 OK", value),
            Err(e) => ("400 Bad Request", json!({ "error": e })),
        };
        return respond(
            &mut stream,
            status,
            "application/json",
            body.to_string().as_bytes(),
        );
    }
    if req.method != "GET" {
        return respond(&mut stream, "400 Bad Request", "text/plain", b"bad request");
    }

    if req.path == "/ws" {
        let origin_ok = match &outside {
            None => req
                .header("origin")
                .is_some_and(|o| hosts.iter().any(|h| o == format!("http://{h}"))),
            // Exactly the address, said once: no other page opens the view through it.
            Some(o) => only(&req, "origin").is_some_and(|v| v == o.origin),
        };
        let key = web.key();
        let from_outside = outside.is_some();
        let key_ok = req
            .header("sec-websocket-protocol")
            .is_some_and(|p| same(p.trim(), &key));
        let ws_key = req.header("sec-websocket-key");
        let (true, true, Some(ws_key)) = (origin_ok, key_ok, ws_key) else {
            return respond(&mut stream, "403 Forbidden", "text/plain", b"refused");
        };
        let accept = tungstenite::handshake::derive_accept_key(ws_key.as_bytes());
        write!(
            stream,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: {key}\r\n\r\n"
        )?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_millis(10)))?;
        // A view that stops reading ends after this long, instead of holding remora in its
        // write for ever.
        stream.set_write_timeout(Some(Duration::from_secs(WRITE_TIMEOUT_S)))?;
        let ws = WebSocket::from_raw_socket(Patient(stream), Role::Server, None);
        let viewer = hub.new_viewer();
        // Cut off by a new key, and from outside also by a change of the address.
        stream_board(ws, hub, web, viewer, || {
            web.generation() == generation
                && (!from_outside || web.outside_generation() == outside_generation)
        });
        // However it ended: a line open there no longer holds a restart up.
        hub.set_line_open(viewer, false);
        hub.drop_viewer(viewer);
        return Ok(());
    }

    if req.path == "/favicon.png" {
        let size = 64;
        let png =
            crate::shot::encode_png(&crate::icon::pixels(size), size, size).unwrap_or_default();
        return respond(&mut stream, "200 OK", "image/png", &png);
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

/// One session as the browser view and the command line get it.
fn describe(session: &Session) -> Value {
    json!({
        "id": session.id,
        "title": session.title(),
        "state": session.state().name(),
        "note": session.note(),
        // A number, "?" when unknown, missing without an agent.
        "cost": session.cost().map(|c| c.map_or(json!("?"), |n| json!(n))),
        "busy": session.busy(),
        "whole": session.whole_screen(),
        "outside": session.outside(),
        // Whole seconds: the board is sent again when this changes, once a second.
        "making": session.making().map(|(step, ms)| json!({ "step": step, "ms": ms / 1000 * 1000 })),
        "place": session.place(),
        "cwd": session.cwd(),
        "fixed": session.fixed_size(),
        "group": { "key": session.group().key, "name": session.group().name,
                   "branch": session.group().branch, "depth": session.group().depth },
        "badge": session.badge().map(|b| json!({ "text": b.text, "tone": b.tone.name() })),
        "short_badge": session.short_badge().map(|b| b.text),
        "thread": session.pr().and_then(|p| p.thread),
        "pr_url": session.pr().and_then(|p| p.url),
        // The key the user gave it, 0 to 9, or null (#185). 0 is a number like any other.
        "number": session.number(),
        "comes_back": session.comes_back(),
    })
}

/// The key of the worktree each session's worktree stands under; None at the top. From
/// the list's order, in which a worktree follows the one it stands under (`Hub::regroup`),
/// as `ui::parent_names` reads it for the headings.
fn parent_keys(sessions: &[Arc<Session>]) -> Vec<Option<String>> {
    let mut stack: Vec<(u8, String)> = Vec::new();
    let mut out = Vec::with_capacity(sessions.len());
    let (mut key, mut parent): (Option<String>, Option<String>) = (None, None);
    for session in sessions {
        let group = session.group();
        if key.as_deref() != Some(group.key.as_str()) {
            while stack.last().is_some_and(|(depth, _)| *depth >= group.depth) {
                stack.pop();
            }
            parent = match group.depth {
                0 => None,
                _ => stack.last().map(|(_, key)| key.clone()),
            };
            stack.push((group.depth, group.key.clone()));
            key = Some(group.key);
        }
        out.push(parent.clone());
    }
    out
}

/// A message for the browser view about one session: kind, id, payload.
fn frame(kind: u8, id: u32, payload: &[u8]) -> Message {
    let mut bytes = Vec::with_capacity(5 + payload.len());
    bytes.push(kind);
    bytes.extend_from_slice(&id.to_be_bytes());
    bytes.extend_from_slice(payload);
    Message::binary(bytes)
}

fn size_bytes(cols: u16, rows: u16) -> [u8; 4] {
    let (c, r) = (cols.to_be_bytes(), rows.to_be_bytes());
    [c[0], c[1], r[0], r[1]]
}

pub const FRAME_OUTPUT: u8 = 0;
pub const FRAME_SIZE: u8 = 1;
pub const FRAME_SCREEN: u8 = 2;

/// Sends all sessions to one browser view and takes its key presses and commands, until
/// either side ends.
///
/// To the browser: a text message with the list of sessions (and the header's `update`
/// note, the worktrees off the board, and which build and run of remora this is) whenever
/// it changed, `{}` when nothing was sent for 5 s, and binary frames per session (its
/// screen once, then output and size changes). From the browser:
/// binary input for a session (4 bytes id, then the bytes), and the text commands `new`,
/// `agent`, `start ID shell|agent` (in a dormant tile), `bring KEY` (a worktree off the
/// board), `close ID` and `watch ID` (0 for none).
/// The worktree of a session, for starting something beside it.
fn beside(hub: &Hub, id: Option<u32>) -> Option<PathBuf> {
    hub.get(id?)?.group_dir()
}

/// How long a write to a browser view may wait before the view is given up.
const WRITE_TIMEOUT_S: u64 = 30;

fn stream_board(
    mut ws: WebSocket<Patient<TcpStream>>,
    hub: &Arc<Hub>,
    web: &Web,
    viewer: u32,
    current: impl Fn() -> bool,
) {
    let mut subs: HashMap<u32, Receiver<Msg>> = HashMap::new();
    let mut last_list = String::new();
    let heartbeat = Duration::from_millis(crate::link::HEARTBEAT_MS);
    let mut last_sent = std::time::Instant::now();
    loop {
        // A new key, or another outside address: this view was opened with what no
        // longer holds, and is cut off.
        if !current() {
            let _ = ws.close(None);
            let _ = ws.flush();
            return;
        }
        let sessions = hub.list();
        let mut sent = false;
        // The list first, so the view knows a session before its output arrives.
        // With the header's news about remora itself, which the window shows too.
        let list = json!({
            "sessions": sessions.iter().map(|s| describe(s)).collect::<Vec<_>>(),
            // Which remora this is: a page of another build reloads, and after a restart
            // the view starts again on the board (#163).
            "build": crate::link::BUILD,
            "instance": web.instance,
            "update": hub.header_note(),
            "team": hub.team_view().to_json(),
            "meter": hub.meter().map(|m| m.to_json()),
            "launchers": hub.launchers().iter().map(|l| l.to_json()).collect::<Vec<_>>(),
            "defaults": hub.default_models(),
            "others": crate::control::others(hub)
                .iter()
                .map(|o| json!({ "name": o.name, "branch": o.branch, "key": o.key }))
                .collect::<Vec<_>>(),
        })
        .to_string();
        if list != last_list {
            if ws.write(Message::text(list.clone())).is_err() {
                return;
            }
            last_list = list;
            sent = true;
        }
        subs.retain(|id, _| sessions.iter().any(|s| s.id == *id));
        for session in &sessions {
            let rx = match subs.get(&session.id) {
                Some(rx) => rx,
                None => {
                    let (cols, rows, state, rx) = session.subscribe();
                    let mut payload = size_bytes(cols, rows).to_vec();
                    payload.extend_from_slice(&state);
                    if ws.write(frame(FRAME_SCREEN, session.id, &payload)).is_err() {
                        return;
                    }
                    sent = true;
                    subs.entry(session.id).or_insert(rx)
                }
            };
            loop {
                let msg = match rx.try_recv() {
                    Ok(Msg::Output(bytes)) => frame(FRAME_OUTPUT, session.id, &bytes),
                    Ok(Msg::Size(c, r)) => frame(FRAME_SIZE, session.id, &size_bytes(c, r)),
                    // The list says that it ended.
                    Ok(Msg::Exited) | Err(_) => break,
                };
                if ws.write(msg).is_err() {
                    return;
                }
                sent = true;
            }
        }
        // A quiet connection still says something now and then, so a view can tell it
        // from a dead one after its machine slept (#163). An empty object means nothing.
        if !sent && last_sent.elapsed() >= heartbeat {
            if ws.write(Message::text("{}")).is_err() {
                return;
            }
            sent = true;
        }
        if sent {
            if ws.flush().is_err() {
                return;
            }
            last_sent = std::time::Instant::now();
        }
        let message = ws.read();
        // Read after a write that may have waited long on a view that did not read:
        // access taken away meanwhile, what it sent is not acted on.
        if message.is_ok() && !current() {
            let _ = ws.close(None);
            let _ = ws.flush();
            return;
        }
        match message {
            Ok(Message::Binary(bytes)) if bytes.len() > 4 => {
                // Typing in a browser view counts: a restart when idle waits for calm.
                hub.note_input();
                let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                if let Some(session) = hub.get(id) {
                    session.write(&bytes[4..]);
                }
            }
            Ok(Message::Text(text)) => {
                let mut words = text.split(' ');
                let word = words.next().unwrap_or("");
                let id = words.next().and_then(|v| v.parse::<u32>().ok());
                let kind = words.next().unwrap_or("");
                let failed = match (word, id) {
                    // A picker opened in the view: find out what `default` means now.
                    ("models", _) => {
                        hub.resolve_default_models();
                        None
                    }
                    // Beside the terminal named, in its worktree.
                    ("new", _) => hub.spawn(&[], beside(hub, id).as_deref()).err(),
                    // `agent ID [MODEL [PROMPT...]]`, MODEL `default` for Claude's own.
                    ("agent", _) => {
                        let rest = text.splitn(3, ' ').nth(2).unwrap_or("");
                        let (model, prompt) = model_and_prompt(rest);
                        let dir = beside(hub, id);
                        hub.spawn_agent_with(dir.as_deref(), None, prompt, model)
                            .err()
                    }
                    ("work", Some(id)) => {
                        // `work ID MODEL [from:BASE] NAME PROMPT...`: a new worktree with
                        // its first prompt, for an agent on this model (`default`: Claude's
                        // own), off `here`, `main` or `origin` (`board::Base`).
                        let rest = text.splitn(3, ' ').nth(2).unwrap_or("").trim();
                        let (model, rest) = rest.split_once(' ').unwrap_or((rest, ""));
                        let (base, rest) = match rest.strip_prefix("from:") {
                            Some(r) => {
                                let (b, r) = r.split_once(' ').unwrap_or((r, ""));
                                (crate::board::Base::parse(b).unwrap_or_default(), r)
                            }
                            None => (crate::board::Base::Here, rest),
                        };
                        let (name, prompt) =
                            rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                        let prompt = Some(prompt.trim()).filter(|p| !p.is_empty());
                        let model = crate::board::MODELS.iter().copied().find(|m| *m == model);
                        let from = beside(hub, Some(id));
                        // Its tile is there at once, as in the window (#112).
                        hub.start_worktree(from.as_deref(), name, prompt, model, base)
                            .err()
                    }
                    // `start ID shell` or `start ID agent [MODEL [PROMPT...]]`.
                    ("start", Some(id)) => {
                        let rest = text.splitn(4, ' ').nth(3).unwrap_or("");
                        let (model, prompt) = model_and_prompt(rest);
                        hub.wake_dormant_with(id, kind == "agent", prompt, model)
                            .err()
                    }
                    // `move ID STEP`: that terminal so many places along its worktree.
                    ("move", Some(id)) => {
                        let step = text.split(' ').nth(2).and_then(|s| s.parse().ok());
                        match step.map(|step| hub.move_session(id, step)) {
                            Some(true) => None,
                            _ => Some("nowhere to move it".to_string()),
                        }
                    }
                    // `band ID STEP`: the band of that terminal's worktree a place up or
                    // down among its siblings.
                    ("band", Some(id)) => {
                        let step = text.split(' ').nth(2).and_then(|s| s.parse().ok());
                        let key = hub.get(id).map(|s| s.group().key);
                        match key.zip(step).map(|(key, step)| hub.move_band(&key, step)) {
                            Some(true) => None,
                            _ => Some("nowhere to move it".to_string()),
                        }
                    }
                    // `parent ID automatic|none|group KEY`: what that worktree stands under.
                    ("parent", Some(id)) => {
                        let rest = text.splitn(3, ' ').nth(2).unwrap_or("");
                        let choice = match rest.split_once(' ') {
                            Some(("group", key)) => Some(crate::board::Parent::Group(key.into())),
                            _ if rest == "automatic" => Some(crate::board::Parent::Automatic),
                            _ if rest == "none" => Some(crate::board::Parent::None),
                            _ => None,
                        };
                        match (hub.get(id), choice) {
                            (Some(s), Some(choice)) => {
                                hub.choose_parent(&s.group().key, choice).err()
                            }
                            _ => Some("no such worktree or choice".to_string()),
                        }
                    }
                    // `bring KEY`: a worktree off the board onto it (KEY may hold spaces).
                    ("bring", _) => {
                        let key = text.split_once(' ').map_or("", |(_, k)| k);
                        hub.bring_in(key)
                            .is_none()
                            .then(|| "that worktree is gone".to_string())
                    }
                    ("close", Some(id)) => {
                        if let Some(session) = hub.get(id) {
                            hub.close(&session);
                        }
                        None
                    }
                    // `number ID N`: gives that terminal the key N, or takes it back (#185).
                    ("number", Some(id)) => match kind.parse::<u8>() {
                        Ok(n) => hub.give_number(id, n).err(),
                        Err(_) => Some("a number is 0 to 9".to_string()),
                    },
                    // A key or click in the browser view, and its own line open or not:
                    // a restart when idle waits for both to settle.
                    ("busy", _) => {
                        hub.note_input();
                        None
                    }
                    ("line", _) => {
                        let open = text.ends_with(" open");
                        hub.set_line_open(viewer, open);
                        hub.note_input();
                        None
                    }
                    ("watch", Some(id)) => {
                        for s in &sessions {
                            s.set_watched(viewer, s.id == id);
                            // Looking at a worktree: what changed there is seen.
                            if s.id == id {
                                hub.team_look(&s.group().key);
                            }
                        }
                        None
                    }
                    _ => None,
                };
                if let Some(e) = failed {
                    // Sent now: nothing else may be on its way to flush it.
                    let _ = ws.send(Message::text(json!({ "message": e }).to_string()));
                }
                hub.wake();
            }
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            // Nothing came in time. (A signal that broke the wait is tried again by
            // `Patient`, and past the limit is a timeout too.)
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return,
        }
    }
}

/// `remora ctl restart`: never cuts off a turn or work agents left running in the
/// background unless told to (the owner's call, decision 97). With either it refuses and
/// names the terminals; `when_idle` waits for them, `yes` cuts them off.
fn restart(hub: &Hub, when_idle: bool, yes: bool) -> Result<Value, String> {
    let holding = hub.holding();
    if !holding.is_empty() && !when_idle && !yes {
        let busy = holding_text(&holding);
        return Err(format!(
            "{busy} Run again with --when-idle to wait, or --yes to restart anyway."
        ));
    }
    let wait = when_idle && !holding.is_empty();
    // The caller hears it if the terminals could not come back, not "restarting" (#186).
    // Written again when the restart is decided, and as remora ends.
    hub.write_list_for_restart()
        .map_err(|why| format!("not restarting: {why}"))?;
    hub.request_restart(wait);
    // A worktree being made gets its terminal first, for a while (#179).
    if let Some((dir, _)) = hub.worktree_starting() {
        return Ok(json!({ "said": format!(
            "restarting once the worktree {} is made and its terminal started (at most {} s)",
            crate::git::shown(&dir.to_string_lossy()),
            crate::hub::RESTART_MAKE_WAIT_MS / 1000
        )}));
    }
    // Git removing a worktree is never cut off: the restart waits for it.
    if let Some(dir) = hub.removal_running() {
        return Ok(json!({ "said": format!(
            "restarting once the removal of {} is done",
            crate::git::shown(&dir.to_string_lossy())
        )}));
    }
    Ok(json!({ "said": match wait {
        true => format!(
            "restarting once no agent is mid-turn or has work in the background (now: {})",
            crate::control::names(&holding)
        ),
        false => "restarting".to_string(),
    }}))
}

/// What a restart would cut off, for its refusal: turns as the quit question says them,
/// work in the background apart, never called mid-turn.
fn holding_text(holding: &[Arc<Session>]) -> String {
    let (turns, background): (Vec<_>, Vec<_>) = holding.iter().cloned().partition(|s| s.in_turn());
    if background.is_empty() {
        return crate::control::busy_text(&turns, "Restarting");
    }
    let who = match background.len() {
        1 => "1 agent has".to_string(),
        n => format!("{n} agents have"),
    };
    let left = format!(
        "{who} work in the background: {}",
        crate::control::names(&background)
    );
    if turns.is_empty() {
        return format!("{left}. Restarting cuts that work off.");
    }
    let mid = match turns.len() {
        1 => "1 agent is".to_string(),
        n => format!("{n} agents are"),
    };
    format!(
        "{mid} mid-turn: {}; {left}. Restarting cuts both off.",
        crate::control::names(&turns)
    )
}

/// Carries out one request of `remora ctl`. Nothing here types into a terminal.
fn ctl(hub: &Arc<Hub>, web: &Web, body: &Value) -> Result<Value, String> {
    let id = || {
        body.get("id")
            .and_then(Value::as_u64)
            .map(|id| id as u32)
            .ok_or("this command needs a session id".to_string())
    };
    let session = |id: u32| hub.get(id).ok_or(format!("no session {id}"));
    let ask = |ask: Ask| {
        if hub.request(ask) {
            Ok(json!({}))
        } else {
            Err("this remora has no window".to_string())
        }
    };
    match body.get("cmd").and_then(Value::as_str).unwrap_or("") {
        "list" => {
            let list = hub.list();
            let parents = parent_keys(&list);
            // Read from git's files once per worktree, not once per terminal.
            let mut repos: HashMap<String, Option<String>> = HashMap::new();
            let sessions: Vec<Value> = list
                .iter()
                .zip(parents)
                .map(|(s, parent)| {
                    let mut v = describe(s);
                    if let Some(link) = web.link_to_show(s.id) {
                        v["link"] = json!(link);
                    }
                    // For scripts: the pull request as fields, what the worktree stands
                    // under and which repository it is of. The browser view draws from
                    // the badge and the depth alone.
                    v["pr"] = json!(s.pr().map(|p| p.to_json(s.review())));
                    // Left out where remora does not know it.
                    if let Some(background) = s.background() {
                        v["background"] = json!(background);
                    }
                    v["group"]["parent"] = json!(parent);
                    let repo = repos.entry(s.group().key).or_insert_with(|| {
                        s.group_dir()
                            .and_then(|dir| crate::git::repository_name(&dir))
                    });
                    v["group"]["repo"] = json!(repo);
                    v
                })
                .collect();
            Ok(json!({ "sessions": sessions, "update": hub.header_note(),
                        "team": hub.team_view().to_json() }))
        }
        "new" => {
            let cwd = body.get("cwd").and_then(Value::as_str).map(PathBuf::from);
            let command: Vec<String> = body
                .get("command")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let agent = body.get("agent").and_then(Value::as_bool).unwrap_or(false);
            let text = |key: &str| body.get(key).and_then(Value::as_str);
            let prompt = text("prompt").filter(|p| !p.trim().is_empty());
            let model = text("model").filter(|m| !m.is_empty());
            let resume = text("resume");
            if !agent && (prompt.is_some() || model.is_some() || resume.is_some()) {
                return Err("--prompt, --model and --resume are for --agent".into());
            }
            if let Some(id) = resume.filter(|id| !session_id_ok(id)) {
                return Err(format!(
                    "{id:?} is not a session id: letters, digits, - and _"
                ));
            }
            let session = match (agent, command.is_empty()) {
                (true, true) => hub.spawn_agent_with(cwd.as_deref(), resume, prompt, model)?,
                (true, false) => return Err("give --agent or a command, not both".into()),
                (false, _) => hub.spawn(&command, cwd.as_deref())?,
            };
            hub.wake();
            Ok(json!({ "id": session.id, "link": web.link_to_show(session.id) }))
        }
        "worktree" => {
            let text = |key: &str| body.get(key).and_then(Value::as_str);
            let from = text("from").map(PathBuf::from);
            let name = text("name").ok_or("worktree needs a name")?;
            let prompt = text("prompt").filter(|p| !p.trim().is_empty());
            let model = text("model").filter(|m| !m.is_empty());
            let base = match text("base") {
                Some(b) => crate::board::Base::parse(b).ok_or("base is here, main or origin")?,
                None => crate::board::Base::Here,
            };
            // The tile is on the board at once and shows git at work (#112); the answer
            // still waits for the terminal.
            let tile = hub.start_worktree(from.as_deref(), name, prompt, model, base)?;
            hub.wake();
            let dir = tile
                .start_dir
                .clone()
                .ok_or("the new worktree has no folder")?;
            let session = hub.await_worktree(&dir, std::time::Duration::from_secs(600))?;
            let dir = session.dir().map(|d| d.to_string_lossy().to_string());
            Ok(json!({ "id": session.id, "dir": dir, "link": web.link_to_show(session.id) }))
        }
        // The list of worktrees that could go (#170 step 2): it removes nothing.
        "worktrees" => {
            let sizes = body.get("sizes").and_then(Value::as_bool).unwrap_or(false);
            let under = body.get("under").and_then(Value::as_str);
            let view = hub.worktrees_for_ctl(sizes);
            let rows: Vec<Value> = view
                .rows
                .iter()
                .filter(|r| under.is_none_or(|u| r.under.contains(u)))
                .map(|r| {
                    json!({
                        "path": r.path, "name": r.name, "branch": r.branch, "under": r.under,
                        "idle": r.idle, "pr": r.pr, "size": r.size, "against": r.against,
                    })
                })
                .collect();
            Ok(json!({ "head": view.head, "worktrees": rows }))
        }
        // Without a confirm it only says the plan; with the word and the plan's id it
        // removes the worktree if that is still the plan (#170).
        "remove-worktree" => {
            let text = |key: &str| body.get(key).and_then(Value::as_str);
            let path = PathBuf::from(text("path").ok_or("remove-worktree needs a folder")?);
            match (text("confirm"), text("plan")) {
                (None, _) => {
                    let (plan, lines, can_go) = hub.removal_plan_for_ctl(&path);
                    let lines: Vec<String> = lines.into_iter().map(|(l, _)| l).collect();
                    Ok(json!({ "plan": lines, "id": plan.id(), "can_go": can_go, "path": path }))
                }
                (Some(word), Some(id)) => {
                    let said = hub.remove_for_ctl(&path, word, id)?;
                    hub.wake();
                    Ok(json!({ "said": said }))
                }
                (Some(_), None) => {
                    Err("--confirm needs --plan with the id the plan printed".into())
                }
            }
        }
        "close" => {
            let target = session(id()?)?;
            hub.close(&target);
            hub.wake();
            Ok(json!({}))
        }
        "focus" => {
            let id = id()?;
            session(id)?;
            ask(Ask::Focus(id))
        }
        "restart" => {
            let flag = |key: &str| body.get(key).and_then(Value::as_bool).unwrap_or(false);
            restart(hub, flag("when_idle"), flag("yes"))
        }
        "update" => {
            hub.start_update()?;
            Ok(json!({ "said": "updating; the header says when it is ready" }))
        }
        "login" => {
            let login = body
                .get("login")
                .and_then(Value::as_str)
                .ok_or("remora login needs a login id")?;
            let session = hub.team_login(login)?;
            // Shown in focus, so a device code is seen; without a window, the link.
            let _ = hub.request(Ask::Focus(session.id));
            hub.wake();
            let link = web
                .link_to_show(session.id)
                .unwrap_or_else(|| format!("remora ctl link {}", session.id));
            Ok(json!({ "said": format!("started the login for {login}: {link}") }))
        }
        "overview" => ask(Ask::Overview),
        "next" => ask(Ask::Next),
        "link" if body.get("outside").and_then(Value::as_bool) == Some(true) => {
            let link = web.outside_link().ok_or_else(|| match web.shut() {
                Some(why) => format!("the outside address is off: {why}"),
                None => "no outside address is set (remora outside ADDRESS --login LOGIN)".into(),
            })?;
            Ok(json!({ "link": link }))
        }
        "link" => Ok(match body.get("id") {
            Some(_) => {
                let id = id()?;
                session(id)?;
                json!({ "link": web.link(id) })
            }
            None => json!({ "link": web.overview_link() }),
        }),
        // A new key: every view open now is cut off, old links are refused (#163).
        "new-key" => {
            web.renew_key()?;
            // No link here: what a terminal prints is mirrored into the views.
            Ok(json!({ "said":
                "new key: views open with the old one are cut off; remora ctl link prints the new link"
            }))
        }
        // `remora outside` changed the setting: take it now. Says no link, as above.
        "outside" => {
            let (now, warning) = web.reload_outside()?;
            let said = match now {
                Some(_) => outside_state(web),
                None => "no outside address: a new key cut off every view".to_string(),
            };
            Ok(json!({ "said": match warning {
                Some(w) => format!("{said}; {w}"),
                None => said,
            } }))
        }
        // `remora outside off`: shut first, then the files; what is left is said apart.
        "outside-off" => {
            let left = web.turn_off();
            Ok(json!({
                "said": "no outside address: the door is shut, a new key cut off every view",
                "left": left,
            }))
        }
        // What `remora outside` shows: the running remora's word, not the file's.
        "outside-state" => Ok(json!({ "said": outside_state(web) })),
        other => Err(format!("unknown command {other:?}")),
    }
}

/// Where the outside address stands in this remora: open, off and why, or none.
fn outside_state(web: &Web) -> String {
    match (web.outside(), web.outside_port()) {
        (None, _) => "no outside address".to_string(),
        (Some(o), Some(port)) => format!(
            "{} lets {} in, by 127.0.0.1:{port}; remora ctl link --outside prints the link",
            o.origin,
            o.login.as_deref().unwrap_or("anyone with the link"),
        ),
        (Some(o), None) => format!(
            "{} is set, but the outside address is off: {}",
            o.origin,
            web.shut().unwrap_or_default()
        ),
    }
}

/// The name of remora's own state folder. Not plain "remora": an earlier tool with the
/// same name keeps its state there, and the two must never share files.
const STATE_NAME: &str = "remora-terminals";

/// The folder for what remora keeps between runs.
pub fn state_dir() -> Result<PathBuf, String> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let dir = if let Some(dir) = var("REMORA_STATE_DIR") {
        dir
    } else if cfg!(windows) {
        var("LOCALAPPDATA")
            .ok_or("LOCALAPPDATA is not set")?
            .join(STATE_NAME)
    } else if cfg!(target_os = "macos") {
        var("HOME")
            .ok_or("HOME is not set")?
            .join("Library/Application Support")
            .join(STATE_NAME)
    } else {
        var("XDG_STATE_HOME")
            .or_else(|| var("HOME").map(|h| h.join(".local/state")))
            .ok_or("HOME is not set")?
            .join(STATE_NAME)
    };
    Ok(dir)
}

/// Holds the state folder for this run: as long as it lives, no other remora uses the
/// folder. The system lets go of it when the process ends, also after a crash.
pub struct StateLock {
    _file: std::fs::File,
    dir: PathBuf,
}

impl StateLock {
    /// Notes that this remora quits and still holds the state folder for a few seconds,
    /// while its programs end: one started meanwhile waits for it (#180).
    pub fn note_quitting(&self) {
        let _ = std::fs::write(self.dir.join(QUITTING_NOTE), std::process::id().to_string());
    }
}

/// Takes the state folder for this run, or says which remora has it. Writes nothing in a
/// folder another remora holds.
pub fn lock_state() -> Result<StateLock, String> {
    lock_state_in(&state_dir()?)
}

/// Set for the remora a restart starts: how long it waits for the old one to let go of
/// the state folder before giving up.
const RESTART_WAIT: &str = "REMORA_RESTART_WAIT_MS";

/// When a remora a restart started took the state folder: for a few seconds after, it
/// waits for ports the one before may still hold (`bind`).
static RESTARTED_AT: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// How long the next remora waits for the one before to let go of the state folder. It
/// is started only once that one's programs have ended (`Hub::end_terminals`), so the
/// wait covers the rest of that one's exit. Kept above twice `END_WAIT` all the same,
/// so that it would still do should the next one ever be started earlier.
const SUCCESSOR_WAIT: Duration = Duration::from_secs(15);
const _: () = assert!(SUCCESSOR_WAIT.as_secs() > 2 * crate::hub::END_WAIT.as_secs());

/// Set for the remora a restart starts when the one before handed its terminals over
/// (#186): it picks them up from `HANDOVER_FILE`. Read once, at start.
const HANDOVER: &str = "REMORA_HANDOVER";

/// Where a run without a saved list hands its terminals over, in the state folder.
pub const HANDOVER_FILE: &str = "handover.json";

static HANDED_OVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Takes `REMORA_HANDOVER` out of this remora's environment and remembers it. Called
/// first thing in `main`, before any terminal or thread starts: a terminal must not
/// inherit it, or a remora started from one would look for a handover.
pub fn take_handover_flag() {
    if std::env::var_os(HANDOVER).is_some() {
        std::env::remove_var(HANDOVER);
        HANDED_OVER.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Picks up what a real run starts with, and says where its list goes (#186):
/// - a run that keeps a list reads `sessions.json` and goes on writing it, as before;
/// - a run without one (`--fresh`, `-- COMMAND`) hands its terminals over at a restart,
///   and picks up what the one before handed over if a restart started it.
///
/// A handover left over from a start that never came is removed, never picked up later.
/// Says what the user should hear: a handover that was missing or broken.
pub fn pick_up(hub: &std::sync::Arc<Hub>, keeps_list: bool) -> Result<Option<String>, String> {
    pick_up_in(
        hub,
        &state_dir()?,
        keeps_list,
        HANDED_OVER.load(std::sync::atomic::Ordering::Relaxed),
    )
}

pub fn pick_up_in(
    hub: &std::sync::Arc<Hub>,
    dir: &std::path::Path,
    keeps_list: bool,
    handed_over: bool,
) -> Result<Option<String>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let handover = dir.join(HANDOVER_FILE);
    if keeps_list {
        let _ = std::fs::remove_file(&handover);
        let file = dir.join("sessions.json");
        if let Ok(text) = std::fs::read_to_string(&file) {
            hub.restore(&text);
        }
        hub.persist(file);
        return Ok(None);
    }
    hub.hand_over_to(handover.clone());
    if !handed_over {
        let _ = std::fs::remove_file(&handover);
        return Ok(None);
    }
    let text = match std::fs::read_to_string(&handover) {
        Ok(text) => text,
        Err(e) => {
            return Ok(Some(format!(
                "the terminals of the remora before could not be picked up: {}: {e}",
                handover.display()
            )))
        }
    };
    let whole = serde_json::from_str::<Value>(&text)
        .ok()
        .is_some_and(|v| v["sessions"].is_array());
    if !whole {
        let _ = std::fs::remove_file(&handover);
        return Ok(Some(format!(
            "the terminals of the remora before could not be picked up: {} is damaged",
            handover.display()
        )));
    }
    hub.restore(&text);
    // Removed once they run: a restart again hands over anew.
    let _ = std::fs::remove_file(&handover);
    Ok(None)
}

/// The arguments the remora a restart starts gets (#186). Only what stands before the
/// first `--` is remora's own; after it comes the program a run was started with.
/// - A run with a saved list: the same arguments.
/// - A run that hands over: `--fresh`, and the program is left out: its terminal is
///   ended and not run again (decision 106); the others come from the handover.
pub fn successor_args(args: &[String], hands_over: bool) -> Vec<String> {
    if !hands_over {
        return args.to_vec();
    }
    let own = args.iter().take_while(|a| *a != "--");
    let mut next: Vec<String> = own.filter(|a| *a != "--fresh").cloned().collect();
    next.push("--fresh".into());
    next
}

/// Starts this program again, to pick up the terminals the saved list names, or those
/// this run handed over (`successor_args`). The new one waits for this one to let go of
/// the state folder.
pub fn start_successor(hands_over: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot restart: {e}"))?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut next = std::process::Command::new(exe);
    next.args(successor_args(&args, hands_over))
        .env(RESTART_WAIT, SUCCESSOR_WAIT.as_millis().to_string())
        .stdin(std::process::Stdio::null());
    if hands_over {
        next.env(HANDOVER, "1");
    }
    if !takes_text(&mut std::io::stdout()) {
        next.stdout(std::process::Stdio::null());
    }
    if !takes_text(&mut std::io::stderr()) {
        next.stderr(std::process::Stdio::null());
    }
    next.spawn().map_err(|e| format!("cannot restart: {e}"))?;
    Ok(())
}

/// Whether what remora prints still arrives. remora can outlive the terminal it was
/// started from; `println!` there panics, which ended the next remora as it started.
fn takes_text(out: &mut impl std::io::Write) -> bool {
    writeln!(out, "remora: restarting").is_ok() && out.flush().is_ok()
}

/// Whether a remora holds this state folder now, reached or not: its lock is taken.
pub fn state_locked(dir: &std::path::Path) -> bool {
    let Ok(file) = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("lock"))
    else {
        return false;
    };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

pub fn lock_state_in(dir: &std::path::Path) -> Result<StateLock, String> {
    // A remora started by a restart waits for the one before it to end.
    let wait = std::env::var(RESTART_WAIT)
        .ok()
        .and_then(|ms| ms.parse::<u64>().ok())
        .unwrap_or(0);
    // Read once, at start: the terminals of this remora must not inherit it.
    std::env::remove_var(RESTART_WAIT);
    let start = std::time::Instant::now();
    // One that quits holds the folder while its programs end: started again meanwhile,
    // this one waits for it rather than failing (#180).
    let quitting = dir.join(QUITTING_NOTE);
    loop {
        match lock_state_once(dir) {
            Err(e) if start.elapsed() < Duration::from_millis(wait) && e.contains("another") => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e)
                if start.elapsed() < SUCCESSOR_WAIT
                    && e.contains("another")
                    && quitting.exists() =>
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(lock) => {
                // Left by the one before, which has let go now.
                let _ = std::fs::remove_file(&quitting);
                if wait > 0 {
                    // From now on, for a few seconds, the ports of the one before.
                    let _ = RESTARTED_AT.set(std::time::Instant::now());
                }
                return Ok(lock);
            }
            other => return other,
        }
    }
}

/// The note a remora that quits leaves in its state folder while it ends its programs:
/// one started meanwhile waits for the folder (`lock_state_in`). Removed by the next one
/// to hold the folder.
const QUITTING_NOTE: &str = "quitting";

fn lock_state_once(dir: &std::path::Path) -> Result<StateLock, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join("lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(StateLock {
            _file: file,
            dir: dir.to_path_buf(),
        }),
        Err(std::fs::TryLockError::WouldBlock) => {
            let pid = std::fs::read_to_string(dir.join("instance.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|v| v["pid"].as_u64())
                .map(|pid| format!(" (process {pid})"))
                .unwrap_or_default();
            Err(format!(
                "another remora{pid} is running with the state folder {}. \
                 Close it, or give this one its own folder with REMORA_STATE_DIR.",
                dir.display()
            ))
        }
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// Where remora notes which listener is running, for `remora ctl`.
fn instance_file() -> Result<PathBuf, String> {
    Ok(state_dir()?.join("instance.json"))
}

/// Where remora notes which terminals to start again next time.
pub fn sessions_file() -> Result<PathBuf, String> {
    let dir = state_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir.join("sessions.json"))
}

impl Web {
    /// Notes this listener as the one `remora ctl` talks to. The file holds the key, so
    /// only this user may read it.
    pub fn register(&self) -> Result<(), String> {
        let file = self.instance_path()?;
        let show = file.display().to_string();
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{show}: {e}"))?;
        }
        let text = json!({ "port": self.port, "key": self.key(), "pid": std::process::id() });
        // With an address set the file is this user's alone from its first moment, on
        // Windows too (`outside.rs`). If that cannot be done it is written as without
        // one, and the outside address is off; `remora ctl` works as ever.
        let private = self
            .outside()
            .map(|_| crate::outside::create_private(&file));
        let mut f = match private {
            Some(Ok(f)) => f,
            not => {
                if let Some(Err(e)) = not {
                    self.shut_door(Some(format!("the key for ctl is not yours alone: {e}")));
                }
                let _ = std::fs::remove_file(&file);
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                options.open(&file).map_err(|e| format!("{show}: {e}"))?
            }
        };
        f.write_all(text.to_string().as_bytes())
            .map_err(|e| format!("{show}: {e}"))?;
        Ok(())
    }

    /// Stops listening, on this computer and at the outside door, and returns once both
    /// ports are free, or after a short wait. Before a restart: the remora it starts
    /// listens on the same ports, and this one lets go of them only here, not when its
    /// process ends (#172).
    pub fn close(&self) {
        self.shut_door(None);
        let listening = self.listening.lock().unwrap().take();
        if let Some(listening) = listening {
            listening.stop.store(true, Ordering::SeqCst);
            // The listener waits in `accept`: one connection wakes it.
            let at = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
            let _ = std::net::TcpStream::connect_timeout(&at, CLOSE_WAIT);
            let _ = listening.ended.recv_timeout(CLOSE_WAIT);
        }
    }

    /// Takes the note away again, unless another remora has replaced it since.
    pub fn unregister(&self) {
        if let Ok((port, key)) = self.registered_here() {
            if port == self.port && key == self.key() {
                if let Ok(file) = self.instance_path() {
                    let _ = std::fs::remove_file(file);
                }
            }
        }
    }
}

/// Port and key of the remora that registered last.
pub fn registered() -> Result<(u16, String), String> {
    registered_at(&instance_file()?)
}

fn registered_at(file: &std::path::Path) -> Result<(u16, String), String> {
    let none = "no running remora found (start one, or it was started with --no-web)";
    let text = std::fs::read_to_string(file).map_err(|_| none)?;
    let v: Value = serde_json::from_str(&text).map_err(|_| none)?;
    let port = v["port"].as_u64().ok_or(none)? as u16;
    let key = v["key"].as_str().ok_or(none)?.to_string();
    Ok((port, key))
}

/// Why a request to a running remora got no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Unanswered {
    /// Nothing listens where the note says: no remora runs.
    NotRunning,
    /// It was reached, but answered with an error, or not in time.
    Failed(String),
}

/// Sends one request to a running remora, as `remora ctl` does.
pub fn ctl_request(port: u16, key: &str, body: &Value) -> Result<Value, String> {
    ctl_reach(port, key, body).map_err(|e| match e {
        Unanswered::NotRunning => "no running remora: the one started last is gone".into(),
        Unanswered::Failed(e) => e,
    })
}

/// As `ctl_request`, telling apart a remora that is not there from one that failed.
pub fn ctl_reach(port: u16, key: &str, body: &Value) -> Result<Value, Unanswered> {
    fn failed<E>(_: E) -> Unanswered {
        Unanswered::Failed("remora did not answer in time".into())
    }
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|_| Unanswered::NotRunning)?;
    // A new worktree waits for git, which can take minutes (#112): past the server's
    // own limit, so its answer says what happened rather than "gone".
    let wait = match body["cmd"].as_str() {
        // Removing a large worktree can take long too.
        Some("worktree" | "remove-worktree" | "worktrees") => 620,
        _ => 10,
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(wait)))
        .map_err(failed)?;
    let body = body.to_string();
    write!(
        stream,
        "POST /ctl HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Remora-Key: {key}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .map_err(failed)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(failed)?;
    let (head, text) = answer.split_once("\r\n\r\n").ok_or_else(|| failed(()))?;
    let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    if head.starts_with("HTTP/1.1 200") {
        Ok(value)
    } else {
        let e = value["error"].as_str().unwrap_or("refused").to_string();
        Err(Unanswered::Failed(e))
    }
}

/// `MODEL PROMPT...` from the browser: a model remora offers (`default` or anything else:
/// Claude Code's own) and the first prompt, if any.
fn model_and_prompt(rest: &str) -> (Option<&'static str>, Option<&str>) {
    let (model, prompt) = rest.trim().split_once(' ').unwrap_or((rest.trim(), ""));
    let model = crate::board::MODELS.iter().copied().find(|m| *m == model);
    (model, Some(prompt.trim()).filter(|p| !p.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::{Message, Role};

    /// A socket that is interrupted `times` times before each call goes through.
    struct Fussy {
        times: usize,
        left: usize,
        limit: Option<std::time::Duration>,
        input: std::io::Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Fussy {
        fn new(times: usize, limit: Option<std::time::Duration>, input: &[u8]) -> Self {
            let input = std::io::Cursor::new(input.to_vec());
            let (left, output) = (times, Vec::new());
            Fussy {
                times,
                left,
                limit,
                input,
                output,
            }
        }
        fn interrupted(&mut self) -> bool {
            if self.left == 0 {
                self.left = self.times;
                return false;
            }
            self.left -= 1;
            true
        }
    }

    fn interrupted() -> std::io::Error {
        std::io::Error::from(std::io::ErrorKind::Interrupted)
    }

    impl std::io::Read for Fussy {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.interrupted() {
                true => Err(interrupted()),
                false => self.input.read(buf),
            }
        }
    }

    impl std::io::Write for Fussy {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            match self.interrupted() {
                true => Err(interrupted()),
                false => self.output.write(buf),
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            match self.interrupted() {
                true => Err(interrupted()),
                false => Ok(()),
            }
        }
    }

    impl super::Limits for Fussy {
        fn read_limit(&self) -> Option<std::time::Duration> {
            self.limit
        }
        fn write_limit(&self) -> Option<std::time::Duration> {
            self.limit
        }
    }

    #[test]
    fn a_signal_does_not_end_a_read_or_a_write() {
        use std::io::{Read, Write};
        let five = Some(std::time::Duration::from_secs(5));
        let mut socket = super::Patient(Fussy::new(1, five, b"x"));
        let mut byte = [0u8; 1];
        assert_eq!(socket.read(&mut byte).unwrap(), 1);
        assert_eq!(&byte, b"x");
        assert_eq!(socket.write(b"y").unwrap(), 1);
        socket.flush().unwrap();
        assert_eq!(socket.0.output, b"y");
        // Without a limit too: the call itself has none then.
        let mut socket = super::Patient(Fussy::new(3, None, b"x"));
        assert_eq!(socket.read(&mut byte).unwrap(), 1);
    }

    #[test]
    fn a_view_hears_its_message_though_a_signal_broke_the_read() {
        // A text frame "hi" as a server sends it, read by the client side.
        let frame = [0x81, 0x02, b'h', b'i'];
        let five = Some(std::time::Duration::from_secs(5));
        let socket = super::Patient(Fussy::new(1, five, &frame));
        let mut ws = tungstenite::WebSocket::from_raw_socket(socket, Role::Client, None);
        assert_eq!(ws.read().unwrap(), Message::text("hi"));
        // Unwrapped, the same read ends the view, as it did.
        let socket = Fussy::new(1, five, &frame);
        let mut ws = tungstenite::WebSocket::from_raw_socket(socket, Role::Client, None);
        assert!(
            matches!(ws.read(), Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::Interrupted)
        );
    }

    #[test]
    fn a_socket_interrupted_for_ever_still_ends_at_its_time_limit() {
        use std::io::Read;
        let limit = std::time::Duration::from_millis(50);
        let mut socket = super::Patient(Fussy::new(usize::MAX, Some(limit), b"x"));
        let start = std::time::Instant::now();
        let e = socket.read(&mut [0u8; 1]).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= limit && start.elapsed() < limit * 40);
    }

    #[test]
    fn the_browser_view_is_told_each_terminals_number_zero_too() {
        use crate::session::Clock;
        let hub = crate::hub::Hub::new(Clock::fixed(), || {});
        let (a, b) = (hub.add_scripted("a", 80, 24), hub.add_scripted("b", 80, 24));
        hub.give_number(a.id, 0).unwrap();
        assert_eq!(super::describe(&a)["number"], serde_json::json!(0));
        assert!(super::describe(&b)["number"].is_null());
        assert_eq!(super::describe(&a)["comes_back"], serde_json::json!(true));
    }

    #[test]
    fn a_restart_gives_the_next_remora_the_same_arguments_or_fresh_without_the_program() {
        use super::successor_args;
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // A run with a saved list: as it was, never `--fresh`.
        assert_eq!(
            successor_args(&v(&["serve", "--port", "1"]), false),
            v(&["serve", "--port", "1"])
        );
        assert_eq!(successor_args(&v(&[]), false), v(&[]));
        // A run that hands over goes on as a fresh run.
        assert_eq!(
            successor_args(&v(&["serve", "--fresh"]), true),
            v(&["serve", "--fresh"])
        );
        assert_eq!(
            successor_args(&v(&["--fresh", "--all-worktrees"]), true),
            v(&["--all-worktrees", "--fresh"])
        );
        // The program is not run again, with its own `--fresh` and all.
        assert_eq!(
            successor_args(&v(&["--port", "1", "--", "cmd", "--fresh"]), true),
            v(&["--port", "1", "--fresh"])
        );
        assert_eq!(
            successor_args(&v(&["serve", "--", "--"]), true),
            v(&["serve", "--fresh"])
        );
    }

    fn pick_up_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(crate::test_dir()).join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("state")).unwrap();
        std::fs::create_dir_all(dir.join("here")).unwrap();
        dir
    }

    fn list_of(dir: &std::path::Path) -> String {
        serde_json::json!({ "sessions": [{ "dir": dir.to_string_lossy(), "agent": false }] })
            .to_string()
    }

    #[test]
    fn a_fresh_run_picks_up_what_was_handed_over_and_never_the_saved_list() {
        use super::{pick_up_in, HANDOVER_FILE};
        use crate::session::Clock;
        let root = pick_up_dir("pick-up");
        let state = root.join("state");
        let list = list_of(&root.join("gone-old"));
        std::fs::write(state.join("sessions.json"), &list).unwrap();
        std::fs::write(state.join(HANDOVER_FILE), list_of(&root.join("here"))).unwrap();
        let hub = Arc::new(crate::hub::Hub::new(Clock::real(), || {}));
        assert_eq!(pick_up_in(&hub, &state, false, true), Ok(None));
        assert_eq!(hub.list().len(), 1);
        assert!(
            hub.hands_over(),
            "a fresh run again: it hands over at its restart"
        );
        assert!(
            !state.join(HANDOVER_FILE).exists(),
            "picked up, then removed"
        );
        assert_eq!(
            std::fs::read_to_string(state.join("sessions.json")).unwrap(),
            list
        );
        for s in hub.list() {
            s.kill();
        }
        hub.cleanup();
    }

    #[test]
    fn a_handover_that_is_missing_or_damaged_starts_empty_and_says_so() {
        use super::{pick_up_in, HANDOVER_FILE};
        use crate::session::Clock;
        let root = pick_up_dir("pick-up-broken");
        let state = root.join("state");
        let list = list_of(&root.join("here"));
        std::fs::write(state.join("sessions.json"), &list).unwrap();
        for handover in [None, Some("{\"sessions\": [{\"dir\""), Some("[]")] {
            if let Some(text) = handover {
                std::fs::write(state.join(HANDOVER_FILE), text).unwrap();
            }
            let hub = Arc::new(crate::hub::Hub::new(Clock::real(), || {}));
            let said = pick_up_in(&hub, &state, false, true).unwrap();
            assert!(
                said.unwrap().contains("could not be picked up"),
                "{handover:?}"
            );
            assert!(hub.list().is_empty(), "never the saved list: {handover:?}");
            assert!(!state.join(HANDOVER_FILE).exists());
        }
        assert_eq!(
            std::fs::read_to_string(state.join("sessions.json")).unwrap(),
            list
        );
    }

    #[test]
    fn a_handover_left_over_is_removed_at_a_start_no_restart_began() {
        use super::{pick_up_in, HANDOVER_FILE};
        use crate::session::Clock;
        let root = pick_up_dir("pick-up-leftover");
        let state = root.join("state");
        let handover = list_of(&root.join("here"));
        // A fresh start: nothing runs.
        std::fs::write(state.join(HANDOVER_FILE), &handover).unwrap();
        let hub = Arc::new(crate::hub::Hub::new(Clock::real(), || {}));
        assert_eq!(pick_up_in(&hub, &state, false, false), Ok(None));
        assert!(hub.list().is_empty());
        assert!(!state.join(HANDOVER_FILE).exists());
        // A normal start: its own list, and it keeps writing that.
        std::fs::write(state.join(HANDOVER_FILE), &handover).unwrap();
        let hub = Arc::new(crate::hub::Hub::new(Clock::real(), || {}));
        assert_eq!(pick_up_in(&hub, &state, true, false), Ok(None));
        assert!(hub.list().is_empty(), "no sessions.json: nothing");
        assert!(!hub.hands_over());
        assert!(!state.join(HANDOVER_FILE).exists());
        hub.freeze();
    }

    #[test]
    fn the_browser_names_a_model_remora_offers_and_a_first_prompt() {
        use super::model_and_prompt;
        assert_eq!(
            model_and_prompt("haiku fix it"),
            (Some("haiku"), Some("fix it"))
        );
        assert_eq!(model_and_prompt("default"), (None, None));
        assert_eq!(model_and_prompt("default  "), (None, None));
        assert_eq!(model_and_prompt(""), (None, None));
        assert_eq!(model_and_prompt("gpt hi"), (None, Some("hi")));
    }

    use super::*;

    #[test]
    fn a_taken_port_is_waited_for_only_while_a_restarted_remora_starts() {
        use std::time::Instant;
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        // Restarted long ago, as `remora outside --port` would be: an error at once.
        let long_ago = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        let _ = RESTARTED_AT.set(long_ago);
        let asked = Instant::now();
        assert!(bind(port).is_err());
        assert!(
            asked.elapsed() < Duration::from_secs(1),
            "{:?}",
            asked.elapsed()
        );
        // While it starts: the port the one before lets go of a moment later.
        let asked = Instant::now();
        let freed = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let got = bind_until(port, Some(Instant::now() + PORT_WAIT));
        freed.join().unwrap();
        assert!(got.is_ok(), "{got:?}");
        assert!(asked.elapsed() >= Duration::from_millis(250));
    }
    #[test]
    fn a_closed_terminal_is_noticed_before_a_restart_prints_to_it() {
        struct Gone;
        impl std::io::Write for Gone {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("Input/output error"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert!(!takes_text(&mut Gone));
        assert!(takes_text(&mut Vec::new()));
    }

    #[test]
    fn a_second_remora_on_the_same_state_folder_stops_and_changes_nothing() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("state-lock");
        let _ = std::fs::remove_dir_all(&root);
        let one = root.join("one");
        let held = lock_state_in(&one).unwrap();
        let note = r#"{"port":1234,"key":"k","pid":4242}"#;
        std::fs::write(one.join("instance.json"), note).unwrap();
        let before: Vec<_> = std::fs::read_dir(&one).unwrap().flatten().collect();

        let refused = lock_state_in(&one).err().unwrap();
        assert!(refused.contains("process 4242"), "{refused}");
        assert!(refused.contains("REMORA_STATE_DIR"), "{refused}");
        let after: Vec<_> = std::fs::read_dir(&one).unwrap().flatten().collect();
        assert_eq!(before.len(), after.len());
        assert_eq!(
            std::fs::read_to_string(one.join("instance.json")).unwrap(),
            note
        );

        // Another folder runs side by side.
        let two = lock_state_in(&root.join("two")).unwrap();
        // Once the first is gone, its folder is free again.
        drop(held);
        let again = lock_state_in(&one).unwrap();
        drop((two, again));
    }

    #[test]
    fn a_remora_started_while_one_quits_waits_for_the_state_folder() {
        // The one before still ends its programs: the next waits, then has the folder,
        // and the note is gone (#180). Without the note it stops at once, as before.
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("state-lock-quitting");
        let _ = std::fs::remove_dir_all(&root);
        let held = lock_state_in(&root).unwrap();
        held.note_quitting();
        let asked = std::time::Instant::now();
        let next = std::thread::spawn({
            let root = root.clone();
            move || lock_state_in(&root)
        });
        std::thread::sleep(Duration::from_millis(800));
        assert!(!next.is_finished(), "it did not wait");
        drop(held);
        let next = next.join().unwrap().unwrap();
        assert!(asked.elapsed() >= Duration::from_millis(800));
        assert!(!root.join(QUITTING_NOTE).exists());
        let refused = lock_state_in(&root).err().unwrap();
        assert!(refused.contains("another remora"), "{refused}");
        drop(next);
    }

    #[test]
    fn a_port_asked_for_that_is_taken_is_an_error_and_the_default_falls_back() {
        let hub = Hub::new(crate::session::Clock::real(), || {});
        let taken = start(hub.clone(), 0).unwrap();
        let refused = start_on(hub.clone(), Some(taken.port)).err().unwrap();
        assert!(refused.contains(&taken.port.to_string()), "{refused}");
        // Whether or not the default port is free here, the default always listens.
        let default = start_on(hub.clone(), None).unwrap();
        let other = start_on(hub, None).unwrap();
        assert_ne!(default.port, other.port);
    }
}
