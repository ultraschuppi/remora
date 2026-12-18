//! Scripted sessions: recorded or hand-written terminal output on a timeline. A scenario
//! stands in for real agents, so the UI can be tried, and rendered to images, with the same
//! content every time.
//!
//! Format, one item per line:
//!
//! ```text
//! # comment
//! session auth-fix          starts a session (optional: `session name 100x30`)
//! @0 text                   output at 0 ms from the scenario start
//! @+400 text                output 400 ms after the previous line of this session
//! @+400x20 text             the same output 20 times, 400 ms apart (a spinner, say)
//! ^+300 {"hook_event_name":"Stop"}
//!                           an agent hook event, as Claude Code would send it
//! $+500                     the program ends
//! ```
//!
//! Times work the same for all three kinds of line. Escapes in output text: `\e` (ESC),
//! `\n` (new line, sent as CR LF), `\r`, `\t`, `\\`, `\xNN`.

use std::sync::Arc;
use std::time::Duration;

use crate::hub::Hub;
use crate::session::Session;

#[derive(Clone)]
pub enum Event {
    Output(Vec<u8>),
    /// The JSON an agent hook passes on.
    Hook(String),
    End,
}

pub struct Script {
    pub name: String,
    pub cols: u16,
    pub rows: u16,
    /// (milliseconds from the start, what happens)
    pub events: Vec<(u64, Event)>,
}

pub struct Scenario {
    pub scripts: Vec<Script>,
}

fn unescape(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            continue;
        }
        match chars.next() {
            Some('e') => out.push(0x1b),
            Some('n') => out.extend_from_slice(b"\r\n"),
            Some('r') => out.push(b'\r'),
            Some('t') => out.push(b'\t'),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                let byte = u8::from_str_radix(&hex, 16).map_err(|_| format!("bad \\x{hex}"))?;
                out.push(byte);
            }
            other => return Err(format!("unknown escape \\{}", other.unwrap_or(' '))),
        }
    }
    Ok(out)
}

fn apply(session: &Session, event: &Event) {
    match event {
        Event::Output(bytes) => session.feed(bytes),
        Event::Hook(json) => session.hook(json),
        Event::End => session.end(),
    }
}

impl Scenario {
    pub fn parse(text: &str) -> Result<Scenario, String> {
        let mut scripts: Vec<Script> = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let err = |what: String| format!("line {}: {what}", n + 1);
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("session ") {
                let mut parts = rest.split_whitespace();
                let name = parts.next().ok_or(err("session needs a name".into()))?;
                let (cols, rows) = match parts.next() {
                    Some(size) => size
                        .split_once('x')
                        .and_then(|(c, r)| Some((c.parse().ok()?, r.parse().ok()?)))
                        .ok_or(err(format!("bad size {size}, expected like 100x30")))?,
                    None => (100, 30),
                };
                scripts.push(Script {
                    name: name.to_string(),
                    cols,
                    rows,
                    events: Vec::new(),
                });
                continue;
            }
            let kind = line.chars().next().unwrap_or(' ');
            if !"@^$".contains(kind) {
                return Err(err(
                    "expected `session NAME`, `@TIME TEXT`, `^TIME JSON` or `$TIME`".into(),
                ));
            }
            let script = scripts
                .last_mut()
                .ok_or(err("an event before the first session".into()))?;
            let rest = &line[1..];
            let (time, text) = rest.split_once(' ').unwrap_or((rest, ""));
            let event = match kind {
                '@' => Event::Output(unescape(text).map_err(err)?),
                '^' => Event::Hook(text.trim().to_string()),
                _ => Event::End,
            };
            let last = script.events.last().map(|e| e.0).unwrap_or(0);
            let bad = || err(format!("bad time {kind}{time}"));
            if let Some(relative) = time.strip_prefix('+') {
                // `+400x20`: the same thing 20 times, 400 ms apart.
                let (delta, times) = relative.split_once('x').unwrap_or((relative, "1"));
                let delta = delta.parse::<u64>().map_err(|_| bad())?;
                let times = times.parse::<u64>().map_err(|_| bad())?;
                for i in 1..=times.min(10_000) {
                    script.events.push((last + delta * i, event.clone()));
                }
            } else {
                let at = time.parse::<u64>().map_err(|_| bad())?;
                if at < last {
                    return Err(err(format!("time {kind}{time} goes backwards")));
                }
                script.events.push((at, event));
            }
        }
        if scripts.is_empty() {
            return Err("the scenario has no session".into());
        }
        Ok(Scenario { scripts })
    }

    pub fn load(path: &std::path::Path) -> Result<Scenario, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Scenario::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Adds one session per script to the hub and returns all events in time order.
    fn cast(&self, hub: &Hub) -> Vec<(u64, Arc<Session>, Event)> {
        let mut all = Vec::new();
        for script in &self.scripts {
            let session = hub.add_scripted(&script.name, script.cols, script.rows);
            for (at, event) in &script.events {
                all.push((*at, session.clone(), event.clone()));
            }
        }
        all.sort_by_key(|e| e.0);
        all
    }

    /// Adds the sessions to the hub and returns a player that feeds them step by step on
    /// the hub's fixed clock. For images and tests.
    pub fn start(&self, hub: &Hub) -> Player {
        Player {
            events: self.cast(hub),
            next: 0,
        }
    }

    /// Plays in real time on another thread. For trying the UI by hand.
    pub fn play_live(&self, hub: &Arc<Hub>) {
        let events = self.cast(hub);
        let hub = hub.clone();
        std::thread::spawn(move || {
            let start = hub.clock.now();
            for (at, session, event) in events {
                let due = start + at;
                let now = hub.clock.now();
                if due > now {
                    std::thread::sleep(Duration::from_millis(due - now));
                }
                if !session.exited() {
                    apply(&session, &event);
                }
                hub.wake();
            }
        });
    }
}

/// A scenario being played by hand: time moves only when `advance` says so.
pub struct Player {
    events: Vec<(u64, Arc<Session>, Event)>,
    next: usize,
}

impl Player {
    /// Plays everything up to `until_ms` and leaves the clock there. A session that has
    /// ended meanwhile ignores the rest of its script.
    pub fn advance(&mut self, hub: &Hub, until_ms: u64) {
        while let Some((at, session, event)) = self.events.get(self.next) {
            if *at > until_ms {
                break;
            }
            hub.clock.set(*at);
            if !session.exited() {
                apply(session, event);
            }
            self.next += 1;
        }
        hub.clock.set(until_ms);
    }
}
