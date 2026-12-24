//! Team programs, protocol 1 (`docs/team-programs.md`, agreed in #66): a program the user
//! names in `team-programs.json` brings data only a team can know. remora runs it once
//! per call, shows its answers and never trusts them beyond what that text allows: a
//! failed, late or garbled reply is `?`, never the last good value.

use crate::git::{Pr, ReviewState, TeamReview};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const PROTOCOL: u64 = 1;
pub const DESCRIBE_LIMIT: Duration = Duration::from_secs(5);
pub const LOGIN_LIMIT: Duration = Duration::from_secs(10);
pub const ITEMS_LIMIT: Duration = Duration::from_secs(30);
/// The most of stdout that is read; a longer reply is a failed call.
pub const REPLY_CAP: usize = 1 << 20;
/// Asked no more often than this, whatever the program says.
pub const FLOOR_MS: u64 = 60_000;
/// Program text: stage words, labels and names.
pub const TEXT_MAX: usize = 40;
/// Item titles, cut in the middle: ids often differ only at the end.
pub const TITLE_MAX: usize = 60;

/// A program as the user names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub id: String,
    pub command: Vec<String>,
}

fn word_chars(text: &str, extra: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// The programs of `team-programs.json`. None for a file that is not a list; an entry
/// without a good id or command, or with an id taken before, is left out.
pub fn parse_programs(text: &str) -> Option<Vec<Program>> {
    let v: Value = serde_json::from_str(text).ok()?;
    let list = v.as_array()?;
    let mut programs: Vec<Program> = Vec::new();
    for entry in list {
        let Some(id) = entry["id"].as_str().filter(|id| word_chars(id, "-")) else {
            continue;
        };
        let command: Vec<String> = entry["command"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect();
        let whole = entry["command"].as_array().map_or(0, Vec::len) == command.len();
        if command.is_empty() || !whole || programs.iter().any(|p| p.id == id) {
            continue;
        }
        programs.push(Program {
            id: id.to_string(),
            command,
        });
    }
    Some(programs)
}

/// One line of the program's text: control characters out, cut at the end.
pub fn clean(text: &str, max: usize) -> String {
    let one: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let one = one.trim();
    if one.chars().count() <= max {
        return one.to_string();
    }
    let mut cut: String = one.chars().take(max.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

/// The same, cut in the middle, so that the end stays.
pub fn clean_middle(text: &str, max: usize) -> String {
    let one = clean(text, usize::MAX);
    let n = one.chars().count();
    if n <= max {
        return one;
    }
    let tail = (max - 1) / 2;
    let head = max - 1 - tail;
    let chars: Vec<char> = one.chars().collect();
    let mut cut: String = chars[..head].iter().collect();
    cut.push('\u{2026}');
    cut.extend(&chars[n - tail..]);
    cut
}

/// What one call gave.
#[derive(Debug, PartialEq)]
pub enum Reply {
    Ok(Value),
    /// Another protocol than 1.
    Protocol(u64),
    Failed,
}

/// Runs `command` once: the request on stdin, one JSON object back on stdout. stderr goes
/// to `log`, its last 20 lines. A program over `limit` is stopped. Never blocks for
/// longer than `limit` and a second, even when the program leaves a child behind that
/// keeps its pipes open.
pub fn call(
    command: &[String],
    cwd: &Path,
    request: &Value,
    limit: Duration,
    log: &mut dyn FnMut(&str),
) -> Reply {
    let Some((program, args)) = command.split_first() else {
        return Reply::Failed;
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(mut child) = cmd.spawn() else {
        log(&format!("{program} could not be started"));
        return Reply::Failed;
    };
    let (out_tx, out_rx) = mpsc::channel();
    let (err_tx, err_rx) = mpsc::channel();
    // Both pipes are read to their end, so a program that writes much never blocks.
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut buf = [0u8; 16 * 1024];
            let mut over = false;
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if kept.len() + n > REPLY_CAP {
                    over = true;
                } else {
                    kept.extend_from_slice(&buf[..n]);
                }
            }
            let _ = out_tx.send((kept, over));
        });
    }
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut last: Vec<String> = Vec::new();
            let mut text = Vec::new();
            let mut buf = [0u8; 16 * 1024];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                text.extend_from_slice(&buf[..n]);
                // Only whole lines are kept, and only the last ones.
                while let Some(at) = text.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = text.drain(..=at).collect();
                    last.push(String::from_utf8_lossy(&line).trim_end().to_string());
                    if last.len() > 20 {
                        last.remove(0);
                    }
                }
                if text.len() > 64 * 1024 {
                    text.clear();
                }
            }
            if !text.is_empty() {
                last.push(String::from_utf8_lossy(&text).trim_end().to_string());
            }
            let _ = err_tx.send(last.split_off(last.len().saturating_sub(20)));
        });
    }
    if let Some(mut stdin) = child.stdin.take() {
        // A program that does not read its input still gets its call; it may just answer.
        let _ = stdin.write_all(format!("{request}\n").as_bytes());
    }
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                log(&format!("{program} took longer than {}s", limit.as_secs()));
                break None;
            }
        }
    };
    let grace = Duration::from_secs(1);
    if let Ok(lines) = err_rx.recv_timeout(grace) {
        for line in lines.iter().filter(|l| !l.is_empty()) {
            log(line);
        }
    }
    let Some(status) = status else {
        return Reply::Failed;
    };
    let Ok((out, over)) = out_rx.recv_timeout(grace) else {
        return Reply::Failed;
    };
    if !status.success() || over {
        if over {
            log(&format!("{program} wrote more than 1 MiB"));
        }
        return Reply::Failed;
    }
    match serde_json::from_slice::<Value>(&out) {
        Ok(v) if v.is_object() => match v["protocol"].as_u64() {
            Some(PROTOCOL) => Reply::Ok(v),
            Some(other) => Reply::Protocol(other),
            None => Reply::Failed,
        },
        _ => Reply::Failed,
    }
}

/// A login the program watches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub id: String,
    pub label: String,
}

/// The reply to `describe`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Described {
    pub name: String,
    pub logins: Vec<Login>,
    pub items_every_ms: u64,
    pub logins_every_ms: u64,
}

impl Described {
    pub fn from(v: &Value, id: &str) -> Described {
        let every = |key: &str, or: u64| {
            v[key]
                .as_u64()
                .map_or(or, |s| s.saturating_mul(1000))
                .max(FLOOR_MS)
        };
        Described {
            name: v["name"]
                .as_str()
                .map(|n| clean(n, TEXT_MAX))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| id.to_string()),
            logins: v["logins"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| {
                    let id = l["id"].as_str().filter(|id| word_chars(id, "-."))?;
                    let label = clean(l["label"].as_str().unwrap_or(id), TEXT_MAX);
                    Some(Login {
                        id: id.to_string(),
                        label,
                    })
                })
                .collect(),
            items_every_ms: every("items_every_s", 60_000),
            logins_every_ms: every("logins_every_s", 300_000),
        }
    }
}

/// The reply to `login.status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginState {
    Ok,
    Ends(u64),
    Gone,
    Unknown,
}

impl LoginState {
    pub fn from(v: &Value) -> LoginState {
        match v["state"].as_str() {
            Some("ok") => LoginState::Ok,
            Some("ends") => LoginState::Ends(v["ends_in_s"].as_u64().unwrap_or(0)),
            Some("gone") => LoginState::Gone,
            _ => LoginState::Unknown,
        }
    }
}

/// `40m`, `2h 5m`.
pub fn span(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60).max(1);
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// The kinds of item protocol 1 knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Switch,
    /// The alerts of one service, per stage (#135).
    Alert,
    /// Whose turn it is in a pull request's review: one `state`, no stages (#146). Held as
    /// one cell with an empty stage, so news and seen times work as for the others.
    Review,
}

/// An item's state on one stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellState {
    On,
    Off,
    Some,
    Missing,
    Unknown,
    Firing,
    Quiet,
    Review(ReviewState),
}

impl CellState {
    /// A word of another kind counts as unknown: `on` says nothing about an alert.
    fn parse(kind: Kind, text: Option<&str>) -> CellState {
        match (kind, text) {
            (Kind::Switch, Some("on")) => CellState::On,
            (Kind::Switch, Some("off")) => CellState::Off,
            (Kind::Switch, Some("some")) => CellState::Some,
            (Kind::Switch, Some("missing")) => CellState::Missing,
            (Kind::Alert, Some("firing")) => CellState::Firing,
            (Kind::Alert, Some("quiet")) => CellState::Quiet,
            (Kind::Review, text) => CellState::Review(ReviewState::parse(text)),
            _ => CellState::Unknown,
        }
    }

    fn mark(self) -> crate::board::Mark {
        use crate::board::Mark;
        match self {
            CellState::On => Mark::On,
            CellState::Off => Mark::Off,
            CellState::Some => Mark::Some,
            CellState::Missing => Mark::Missing,
            CellState::Unknown => Mark::Unknown,
            CellState::Firing => Mark::Firing,
            CellState::Quiet => Mark::Quiet,
            // Never pinned: a review shows on its pull request's badge.
            CellState::Review(_) => Mark::Unknown,
        }
    }

    fn word(self) -> &'static str {
        match self {
            CellState::On => "on",
            CellState::Off => "off",
            CellState::Some => "some",
            CellState::Missing => "missing",
            CellState::Unknown => "?",
            CellState::Firing => "fires",
            CellState::Quiet => "quiet",
            CellState::Review(r) => r.word().unwrap_or("done"),
        }
    }

    /// A question to a person: news on its first sight, as a firing alert is.
    fn news_at_first_sight(self) -> bool {
        matches!(
            self,
            CellState::Firing | CellState::Review(ReviewState::Asks)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub stage: String,
    pub state: CellState,
    /// Seconds since 1970.
    pub changed_at: Option<i64>,
    pub pending: bool,
}

/// An item of kind `switch` or `alert`: a state per stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switch {
    pub kind: Kind,
    pub id: String,
    /// A path from the request.
    pub worktree: String,
    pub title: String,
    pub link: Option<String>,
    pub cells: Vec<Cell>,
}

/// Seconds since 1970 of an RFC 3339 time: `2026-12-18T10:00:00Z`, `…+01:00`, `….5Z`.
pub fn rfc3339(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = text.get(from..from + len)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi, s) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let mut at = 19;
    if b.get(at) == Some(&b'.') {
        at += 1;
        while b.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
    }
    let offset = match b.get(at)? {
        b'Z' | b'z' if at + 1 == b.len() => 0,
        sign @ (b'+' | b'-') if at + 6 == b.len() && b[at + 3] == b':' => {
            let o = num(at + 1, 2)? * 3600 + num(at + 4, 2)? * 60;
            if *sign == b'+' {
                o
            } else {
                -o
            }
        }
        _ => return None,
    };
    // Days from civil, after Howard Hinnant.
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + s - offset)
}

/// A link that opens as it is (decision 50).
fn plain_link(text: &str) -> Option<String> {
    let rest = text.strip_prefix("https://")?;
    let ok = !rest.is_empty()
        && !rest.starts_with('/')
        && !text.chars().any(|c| c.is_whitespace() || c.is_control());
    ok.then(|| text.to_string())
}

/// The switches of an `items` reply, for the worktrees that were asked about. A stage in
/// `stage_errors` is unknown in every cell; an unknown kind is left out.
pub fn switches(v: &Value, asked: &[String]) -> Vec<Switch> {
    let failed: HashSet<&str> = v["stage_errors"]
        .as_object()
        .map(|m| m.keys().map(String::as_str).collect())
        .unwrap_or_default();
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| {
            let kind = match i["kind"].as_str() {
                Some("switch") => Kind::Switch,
                Some("alert") => Kind::Alert,
                Some("review") => Kind::Review,
                _ => return None,
            };
            let id = i["id"].as_str().filter(|id| !id.is_empty())?;
            let worktree = i["worktree"]
                .as_str()
                .filter(|w| asked.iter().any(|a| a == w))?;
            // A review has no stages: its one state is a cell with an empty stage.
            let one = [json!({"stage": "", "state": i["state"], "changed_at": i["changed_at"]})];
            let cells = match kind {
                Kind::Review => one.iter().collect::<Vec<_>>(),
                _ => i["cells"].as_array().into_iter().flatten().collect(),
            };
            let cells = cells
                .into_iter()
                .filter_map(|c| {
                    let stage = c["stage"].as_str()?;
                    let gone = kind != Kind::Review && failed.contains(stage);
                    Some(Cell {
                        stage: clean(stage, TEXT_MAX),
                        state: match gone {
                            true => CellState::Unknown,
                            false => CellState::parse(kind, c["state"].as_str()),
                        },
                        changed_at: c["changed_at"].as_str().and_then(rfc3339),
                        pending: !gone && c["pending"].as_bool() == Some(true),
                    })
                })
                .collect();
            Some(Switch {
                kind,
                id: id.to_string(),
                worktree: worktree.to_string(),
                title: clean_middle(i["title"].as_str().unwrap_or(id), TITLE_MAX),
                link: i["link"].as_str().and_then(plain_link),
                cells,
            })
        })
        .collect()
}

/// When the user last looked at each cell: `program/item@stage` to its `changed_at`.
#[derive(Default)]
pub struct Seen {
    times: HashMap<String, i64>,
    file: Option<PathBuf>,
}

impl Seen {
    pub fn load(file: PathBuf) -> Seen {
        let times = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<HashMap<String, i64>>(&t).ok())
            .unwrap_or_default();
        Seen {
            times,
            file: Some(file),
        }
    }

    fn key(program: &str, item: &str, stage: &str) -> String {
        format!("{program}/{item}@{stage}")
    }

    /// The first sight of a cell counts as seen, so a new pin shows nothing new; but an
    /// alert that already fires, or a review that asks, is news until the user looks.
    fn first_sight(&mut self, program: &str, s: &Switch) -> bool {
        let mut changed = false;
        for c in s.cells.iter().filter(|c| !c.state.news_at_first_sight()) {
            if let Some(at) = c.changed_at {
                let key = Seen::key(program, &s.id, &c.stage);
                if let std::collections::hash_map::Entry::Vacant(e) = self.times.entry(key) {
                    e.insert(at);
                    changed = true;
                }
            }
        }
        changed
    }

    fn is_new(&self, program: &str, item: &str, c: &Cell) -> bool {
        let seen = self.times.get(&Seen::key(program, item, &c.stage));
        match (c.changed_at, seen) {
            (Some(at), Some(seen)) => at > *seen,
            // Only these are left without a seen time on their first sight.
            (Some(_), None) => c.state.news_at_first_sight(),
            _ => false,
        }
    }

    fn look(&mut self, program: &str, s: &Switch) -> bool {
        let mut changed = false;
        for c in &s.cells {
            if let Some(at) = c.changed_at {
                let key = Seen::key(program, &s.id, &c.stage);
                if self.times.get(&key) != Some(&at) {
                    self.times.insert(key, at);
                    changed = true;
                }
            }
        }
        changed
    }

    fn save(&self) {
        if let Some(file) = &self.file {
            let _ = std::fs::write(file, json!(self.times).to_string());
        }
    }
}

/// How pressing a word is, across the items of one heading: a firing alert, then a
/// waiting request, then a changed switch, then a `?` (#135).
const FIRES: u8 = 0;
const WAITS: u8 = 1;
const CHANGED: u8 = 2;
const UNKNOWN: u8 = 3;

/// The word an item gets on its worktree's heading, the most pressing first, with its
/// rank; `news` is whether it had one before, so that a failure there says `?`. For an
/// alert, `firing` holds the `item@stage` cells that fired in the last good reply.
fn item_word(
    program: &str,
    s: &Switch,
    seen: &Seen,
    news: bool,
    firing: &HashSet<String>,
) -> Option<(u8, String)> {
    if s.kind == Kind::Review {
        // On its pull request's badge, not the heading.
        return None;
    }
    if s.kind == Kind::Alert {
        let fires = s
            .cells
            .iter()
            .rev()
            .find(|c| c.state == CellState::Firing && seen.is_new(program, &s.id, c));
        if let Some(c) = fires {
            return Some((FIRES, format!("{}: {} fires", s.title, c.stage)));
        }
        // A stage that fired and cannot be read now: never let it look quiet.
        let lost = s.cells.iter().any(|c| {
            c.state == CellState::Unknown && firing.contains(&format!("{}@{}", s.id, c.stage))
        });
        return lost.then(|| (UNKNOWN, format!("{}: ?", s.title)));
    }
    if let Some(c) = s.cells.iter().rev().find(|c| c.pending) {
        return Some((WAITS, format!("{}: {} request waits", s.title, c.stage)));
    }
    let changed = s
        .cells
        .iter()
        .rev()
        .find(|c| c.state != CellState::Unknown && seen.is_new(program, &s.id, c));
    if let Some(c) = changed {
        let word = format!("{}: {} {}", s.title, c.stage, c.state.word());
        return Some((CHANGED, word));
    }
    let unknown = s.cells.iter().any(|c| c.state == CellState::Unknown);
    (unknown && news).then(|| (UNKNOWN, format!("{}: ?", s.title)))
}

/// The cells of an alert that count as firing after this reply: those that fire, and
/// those that fired and cannot be read now.
fn still_firing(s: &Switch, before: &HashSet<String>) -> Vec<String> {
    s.cells
        .iter()
        .filter_map(|c| {
            let key = format!("{}@{}", s.id, c.stage);
            let keep = c.state == CellState::Firing
                || (c.state == CellState::Unknown && before.contains(&key));
            keep.then_some(key)
        })
        .collect()
}

/// A pinned switch as the screen shows it: every stage, news marked where it is.
fn switch_pin(program: &str, s: &Switch, seen: &Seen, news: bool) -> crate::board::Pin {
    let cells = s
        .cells
        .iter()
        .map(|c| crate::board::PinCell {
            stage: c.stage.clone(),
            mark: c.state.mark(),
            news: c.pending
                || match s.kind {
                    Kind::Alert => c.state == CellState::Firing && seen.is_new(program, &s.id, c),
                    Kind::Switch => c.state != CellState::Unknown && seen.is_new(program, &s.id, c),
                    Kind::Review => false,
                },
        })
        .collect();
    crate::board::Pin {
        id: format!("{program}/{}", s.id),
        title: s.title.clone(),
        cells,
        news,
    }
}

/// What a program is known to say, run by run.
#[derive(Default)]
struct State {
    program: Option<Program>,
    described: Option<Described>,
    describe_failed: bool,
    protocol: Option<u64>,
    logins: HashMap<String, Option<LoginState>>,
    /// None while the last `items` call failed.
    items: Option<Vec<Switch>>,
    /// The items of the last good reply, for their titles once a call failed.
    last_items: Vec<Switch>,
    /// The pull request number each worktree had in the request of that reply.
    asked_prs: HashMap<String, Option<u64>>,
    /// Items that had a word on the last look.
    news: HashSet<String>,
    /// Alert cells, `item@stage`, that fired in the last good reply (or since, unread).
    firing: HashSet<String>,
    next_items: u64,
    next_logins: u64,
}

/// Every program, what they said, and what the user has seen.
#[derive(Default)]
pub struct Team {
    states: Vec<State>,
    seen: Seen,
    broken: bool,
    /// The words of each worktree, by its path as sent.
    words: HashMap<String, Vec<String>>,
    /// The pinned items of each worktree, by its path as sent.
    pins: HashMap<String, Vec<crate::board::Pin>>,
    /// The review of each worktree's pull request, by its path as sent: at most one, with
    /// the pull request number of the request it answers.
    reviews: HashMap<String, (TeamReview, Option<u64>)>,
}

pub use crate::board::TeamView as View;

impl Team {
    pub fn new(seen: Seen) -> Team {
        Team {
            seen,
            ..Team::default()
        }
    }

    /// Takes the programs of the file; `None` for a file that could not be read as a
    /// list. Programs that stay keep what they said; new ones are described again.
    pub fn set_programs(&mut self, programs: Option<Vec<Program>>) {
        self.broken = programs.is_none();
        let programs = programs.unwrap_or_default();
        let mut old = std::mem::take(&mut self.states);
        for p in programs {
            let kept = old
                .iter()
                .position(|s| s.program.as_ref() == Some(&p))
                .map(|i| old.swap_remove(i));
            self.states.push(kept.unwrap_or_else(|| State {
                program: Some(p),
                ..State::default()
            }));
        }
        // What a program that left said leaves the screen with it.
        self.reword();
    }

    pub fn programs(&self) -> Vec<Program> {
        self.states
            .iter()
            .filter_map(|s| s.program.clone())
            .collect()
    }

    fn state(&mut self, id: &str) -> Option<&mut State> {
        self.states
            .iter_mut()
            .find(|s| s.program.as_ref().is_some_and(|p| p.id == id))
    }

    pub fn described(&self, id: &str) -> Option<Described> {
        let s = self
            .states
            .iter()
            .find(|s| s.program.as_ref().is_some_and(|p| p.id == id))?;
        s.described.clone()
    }

    /// Programs to describe: never described, and not failed since the file was read.
    pub fn to_describe(&self) -> Vec<Program> {
        self.states
            .iter()
            .filter(|s| s.described.is_none() && !s.describe_failed && s.protocol.is_none())
            .filter_map(|s| s.program.clone())
            .collect()
    }

    pub fn take_described(&mut self, id: &str, reply: Reply) {
        let Some(s) = self.state(id) else {
            return;
        };
        match reply {
            Reply::Ok(v) => {
                s.described = Some(Described::from(&v, id));
                s.describe_failed = false;
                s.protocol = None;
            }
            Reply::Protocol(n) => s.protocol = Some(n),
            Reply::Failed => s.describe_failed = true,
        }
    }

    /// The programs whose logins are due at `now`, and the time it is set forward to.
    pub fn logins_due(&mut self, now: u64) -> Vec<(Program, Vec<Login>)> {
        let mut due = Vec::new();
        for s in &mut self.states {
            let (Some(p), Some(d)) = (&s.program, &s.described) else {
                continue;
            };
            if now >= s.next_logins && !d.logins.is_empty() {
                s.next_logins = now + d.logins_every_ms;
                due.push((p.clone(), d.logins.clone()));
            }
        }
        due
    }

    /// Asks again soon: after a login program ended.
    pub fn logins_now(&mut self) {
        for s in &mut self.states {
            s.next_logins = 0;
        }
    }

    pub fn take_login(&mut self, id: &str, login: &str, reply: Reply) {
        let Some(s) = self.state(id) else {
            return;
        };
        let state = match reply {
            Reply::Ok(v) => Some(LoginState::from(&v)),
            Reply::Protocol(n) => {
                s.protocol = Some(n);
                None
            }
            Reply::Failed => None,
        };
        s.logins.insert(login.to_string(), state);
    }

    pub fn items_due(&mut self, now: u64) -> Vec<Program> {
        let mut due = Vec::new();
        for s in &mut self.states {
            let (Some(p), Some(d)) = (&s.program, &s.described) else {
                continue;
            };
            if now >= s.next_items {
                s.next_items = now + d.items_every_ms;
                due.push(p.clone());
            }
        }
        due
    }

    /// Asks for items now: the worktrees on the board changed.
    pub fn items_now(&mut self) {
        for s in &mut self.states {
            s.next_items = 0;
        }
    }

    /// The reply to a request that named no pull request numbers.
    pub fn take_items(&mut self, id: &str, reply: Reply, asked: &[String]) {
        let asked: Vec<(String, Option<u64>)> = asked.iter().map(|w| (w.clone(), None)).collect();
        self.take_items_for(id, reply, &asked);
    }

    /// The reply to an `items` request for these worktrees, with the pull request number
    /// each had in it: a review is only ever shown on that pull request.
    pub fn take_items_for(&mut self, id: &str, reply: Reply, asked: &[(String, Option<u64>)]) {
        let Some(s) = self.state(id) else {
            return;
        };
        let paths: Vec<String> = asked.iter().map(|(w, _)| w.clone()).collect();
        let items = match reply {
            Reply::Ok(v) => Some(switches(&v, &paths)),
            Reply::Protocol(n) => {
                s.protocol = Some(n);
                None
            }
            Reply::Failed => None,
        };
        let mut save = false;
        if let Some(items) = &items {
            for i in items {
                save |= self.seen.first_sight(id, i);
            }
        }
        let s = self.state(id).unwrap();
        if let Some(items) = &items {
            s.last_items = items.clone();
            // A failed call keeps those of the last good reply, which its `?` is about.
            s.asked_prs = asked.iter().cloned().collect();
        }
        s.items = items;
        if save {
            self.seen.save();
        }
        self.reword();
    }

    /// The user looked at a worktree: every cell of its items is seen. True when a seen
    /// time changed.
    pub fn look(&mut self, worktree: &dyn Fn(&str) -> bool) -> bool {
        let mut save = false;
        for s in &self.states {
            let Some(p) = &s.program else { continue };
            for i in s.items.iter().flatten().filter(|i| worktree(&i.worktree)) {
                save |= self.seen.look(&p.id, i);
            }
        }
        if save {
            self.seen.save();
            self.reword();
        }
        save
    }

    fn reword(&mut self) {
        let mut words: HashMap<String, Vec<(u8, String)>> = HashMap::new();
        let mut pins: HashMap<String, Vec<crate::board::Pin>> = HashMap::new();
        let mut reviews: HashMap<String, (TeamReview, Option<u64>)> = HashMap::new();
        for s in &mut self.states {
            let Some(p) = &s.program else { continue };
            let mut news = HashSet::new();
            // A failed call says `review ?`, never the last good state.
            let review = |i: &Switch, seen: Option<&Seen>| {
                let c = i.cells.first()?;
                let CellState::Review(state) = c.state else {
                    return None;
                };
                Some(match seen {
                    Some(seen) => TeamReview {
                        state,
                        news: state == ReviewState::Asks && seen.is_new(&p.id, &i.id, c),
                    },
                    None => TeamReview {
                        state: ReviewState::Unknown,
                        news: false,
                    },
                })
            };
            let seen = s.items.is_some().then_some(&self.seen);
            let list = s.items.as_ref().unwrap_or(&s.last_items);
            for i in list.iter().filter(|i| i.kind == Kind::Review) {
                if let Some(r) = review(i, seen) {
                    let pr = s.asked_prs.get(&i.worktree).copied().flatten();
                    reviews.entry(i.worktree.clone()).or_insert((r, pr));
                }
            }
            match &s.items {
                Some(items) => {
                    let mut firing = HashSet::new();
                    for i in items.iter().filter(|i| i.kind != Kind::Review) {
                        let had = s.news.contains(&i.id);
                        let word = item_word(&p.id, i, &self.seen, had, &s.firing);
                        let pin = switch_pin(&p.id, i, &self.seen, word.is_some());
                        pins.entry(i.worktree.clone()).or_default().push(pin);
                        if let Some(w) = word {
                            news.insert(i.id.clone());
                            words.entry(i.worktree.clone()).or_default().push(w);
                        }
                        if i.kind == Kind::Alert {
                            firing.extend(still_firing(i, &s.firing));
                        }
                    }
                    s.firing = firing;
                }
                // The call failed: what had a word says `?`, never its last word; every
                // pin stays, with nothing known.
                None => {
                    for i in s.last_items.iter().filter(|i| i.kind != Kind::Review) {
                        let fired = i.kind == Kind::Alert
                            && i.cells
                                .iter()
                                .any(|c| s.firing.contains(&format!("{}@{}", i.id, c.stage)));
                        let had = s.news.contains(&i.id) || fired;
                        let mut pin = switch_pin(&p.id, i, &Seen::default(), had);
                        for c in &mut pin.cells {
                            c.mark = crate::board::Mark::Unknown;
                            c.news = false;
                        }
                        pins.entry(i.worktree.clone()).or_default().push(pin);
                        if had {
                            news.insert(i.id.clone());
                            let w = (UNKNOWN, format!("{}: ?", i.title));
                            words.entry(i.worktree.clone()).or_default().push(w);
                        }
                    }
                }
            }
            s.news = news;
        }
        // The most pressing first across the items of a heading; otherwise in order.
        self.words = words
            .into_iter()
            .map(|(k, mut list)| {
                list.sort_by_key(|(rank, _)| *rank);
                (k, list.into_iter().map(|(_, w)| w).collect())
            })
            .collect();
        self.pins = pins;
        self.reviews = reviews;
    }

    /// What a program says of the review of this worktree's pull request (#146), as long
    /// as `pr` is the number the request named: after a switch of branch, nothing until
    /// the program answered for the new one.
    pub fn review(&self, worktree: &str, pr: Option<u64>) -> Option<TeamReview> {
        let (review, asked) = self.reviews.get(worktree)?;
        (*asked == pr).then_some(*review)
    }

    /// The command for `remora login ID`, and the program's id.
    pub fn login_command(&self, login: &str) -> Result<(String, Vec<String>), String> {
        for s in &self.states {
            let (Some(p), Some(d)) = (&s.program, &s.described) else {
                continue;
            };
            if d.logins.iter().any(|l| l.id == login) {
                let mut command = p.command.clone();
                command.extend(["login".to_string(), login.to_string()]);
                return Ok((p.id.clone(), command));
            }
        }
        Err(format!("no team program knows the login {login}"))
    }

    pub fn view(&self) -> View {
        let mut header = Vec::new();
        if self.broken {
            header.push("team-programs.json could not be read".to_string());
        }
        let mut taken: Vec<(String, String)> = Vec::new();
        for s in &self.states {
            let Some(p) = &s.program else { continue };
            if let Some(n) = s.protocol {
                header.push(format!("{} speaks protocol {n}; remora knows 1", p.id));
                continue;
            }
            if s.describe_failed {
                header.push(format!("{}: describe failed", p.id));
                continue;
            }
            let Some(d) = &s.described else { continue };
            for l in &d.logins {
                if let Some((_, first)) = taken.iter().find(|(id, _)| *id == l.id) {
                    header.push(format!("login {} is named twice; {first} has it", l.id));
                    continue;
                }
                taken.push((l.id.clone(), p.id.clone()));
                let (label, id) = (&l.label, &l.id);
                match s.logins.get(&l.id) {
                    None | Some(Some(LoginState::Ok)) => {}
                    Some(Some(LoginState::Ends(left))) => header.push(format!(
                        "{label} login ends in {}: remora login {id}",
                        span(*left)
                    )),
                    Some(Some(LoginState::Gone)) => {
                        header.push(format!("{label} login ended: remora login {id}"))
                    }
                    Some(Some(LoginState::Unknown)) | Some(None) => {
                        header.push(format!("{label} login: ?"))
                    }
                }
            }
        }
        View {
            header,
            words: self.words.clone(),
            pins: self.pins.clone(),
        }
    }
}

/// A worktree's pull request as a request names it. `thread` is the link remora already
/// has, so a program need not read the body again (#146).
pub fn pr_request(p: &Pr) -> Value {
    let mut v = json!({"number": p.number, "state": p.state});
    for (key, value) in [
        ("repo", &p.repo),
        ("merge_sha", &p.merge_sha),
        ("merged_at", &p.merged_at),
        ("thread", &p.thread),
    ] {
        if let Some(value) = value {
            v[key] = json!(value);
        }
    }
    v
}

/// What asks the programs again at once when it changes: the worktrees, and the number
/// and review thread of each one's pull request. A review answers for one pull request,
/// so a switch of branch must not wait for the next turn.
pub fn asked_again_on(
    worktrees: &[(String, Option<String>, Option<Value>)],
) -> Vec<(String, Option<Value>)> {
    worktrees
        .iter()
        .map(|(path, _, pr)| {
            let pr = pr.as_ref().map(|p| json!([p["number"], p["thread"]]));
            (path.clone(), pr)
        })
        .collect()
}

/// The `items` request for these worktrees: (path, branch, pull request).
pub fn items_request(worktrees: &[(String, Option<String>, Option<Value>)]) -> Value {
    let list: Vec<Value> = worktrees
        .iter()
        .map(|(path, branch, pr)| {
            let mut w = json!({ "path": path });
            if let Some(b) = branch {
                w["branch"] = json!(b);
            }
            if let Some(pr) = pr {
                w["pr"] = pr.clone();
            }
            w
        })
        .collect();
    json!({"protocol": PROTOCOL, "call": "items", "worktrees": list})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_file_names_the_programs_and_odd_entries_are_left_out() {
        let file = r#"[{"id": "acme", "command": ["acme", "remora"]},
            {"id": "acme", "command": ["other"]},
            {"id": "bad id", "command": ["x"]},
            {"id": "empty", "command": []},
            {"id": "mixed", "command": ["x", 3]},
            {"id": "b-2", "command": ["b"]}]"#;
        let programs = parse_programs(file).unwrap();
        let ids: Vec<&str> = programs.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["acme", "b-2"]);
        assert_eq!(programs[0].command, ["acme", "remora"]);
        assert!(parse_programs("{ broken").is_none());
        assert!(parse_programs(r#"{"id": "acme"}"#).is_none());
    }

    #[test]
    fn program_text_is_one_line_and_titles_keep_their_end() {
        assert_eq!(clean("a\nb\u{1b}c", 40), "a b c");
        assert_eq!(clean(&"x".repeat(50), 40).chars().count(), 40);
        assert!(clean(&"x".repeat(50), 40).ends_with('\u{2026}'));
        let a = "a.b.c.d.e.f.g.h.i.j.k.l.m.n.o.p.q.r.s.t.u.v.w.x.y.canCreateConfigX";
        let b = "a.b.c.d.e.f.g.h.i.j.k.l.m.n.o.p.q.r.s.t.u.v.w.x.y.canCreateConfigY";
        let (ca, cb) = (clean_middle(a, TITLE_MAX), clean_middle(b, TITLE_MAX));
        assert_eq!(ca.chars().count(), TITLE_MAX);
        assert_ne!(ca, cb, "the end stays");
        assert!(ca.ends_with("ConfigX") && ca.contains('\u{2026}'));
        assert_eq!(clean_middle("short", TITLE_MAX), "short");
    }

    #[test]
    fn times_are_read_as_rfc3339() {
        assert_eq!(rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339("2026-12-18T10:00:00Z"), Some(1_797_588_000));
        assert_eq!(rfc3339("2026-12-18T11:00:00+01:00"), Some(1_797_588_000));
        assert_eq!(rfc3339("2026-12-18T10:00:00.250Z"), Some(1_797_588_000));
        for bad in [
            "2026-12-18",
            "2026-13-18T10:00:00Z",
            "2026-12-18T10:00:00",
            "yesterday",
        ] {
            assert_eq!(rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn describe_has_floors_and_defaults() {
        let d = Described::from(
            &json!({"protocol": 1, "name": "Acme\u{7}", "logins": [
                {"id": "acme-sso", "label": "acme sso"}, {"id": "no way", "label": "x"}],
                "items_every_s": 5}),
            "acme",
        );
        assert_eq!(d.name, "Acme");
        assert_eq!(d.logins.len(), 1);
        assert_eq!(
            d.items_every_ms, FLOOR_MS,
            "never more often than every 60 s"
        );
        assert_eq!(d.logins_every_ms, 300_000);
        assert_eq!(Described::from(&json!({}), "acme").name, "acme");
    }

    #[test]
    fn a_login_says_only_what_needs_a_person_and_never_the_programs_text() {
        let mut team = Team::default();
        team.set_programs(Some(vec![Program {
            id: "acme".into(),
            command: vec!["acme".into()],
        }]));
        team.take_described(
            "acme",
            Reply::Ok(json!({"protocol": 1, "logins": [
                {"id": "acme-sso", "label": "acme sso"}, {"id": "vpn", "label": "vpn"}]})),
        );
        assert_eq!(team.logins_due(0).len(), 1);
        assert!(team.logins_due(1000).is_empty(), "not before its time");
        let said = |state: Value| {
            Reply::Ok(json!({"protocol": 1, "state": state,
            "ends_in_s": 2400, "token": "secret"}))
        };
        team.take_login("acme", "acme-sso", said(json!("ok")));
        team.take_login("acme", "vpn", said(json!("ok")));
        assert!(team.view().header.is_empty());
        team.take_login("acme", "acme-sso", said(json!("ends")));
        team.take_login("acme", "vpn", Reply::Failed);
        assert_eq!(
            team.view().header,
            [
                "acme sso login ends in 40m: remora login acme-sso",
                "vpn login: ?"
            ]
        );
        team.take_login("acme", "acme-sso", said(json!("gone")));
        assert_eq!(
            team.view().header[0],
            "acme sso login ended: remora login acme-sso"
        );
        assert!(!team.view().header.join(" ").contains("secret"));
        let (id, cmd) = team.login_command("acme-sso").unwrap();
        assert_eq!(
            (id.as_str(), cmd),
            (
                "acme",
                vec!["acme".into(), "login".into(), "acme-sso".into()]
            )
        );
        assert!(team.login_command("nope").is_err());
    }

    #[test]
    fn a_failed_describe_a_broken_file_and_another_protocol_are_said_once() {
        let mut team = Team::default();
        team.set_programs(None);
        assert_eq!(team.view().header, ["team-programs.json could not be read"]);
        let p = |id: &str| Program {
            id: id.into(),
            command: vec![id.into()],
        };
        team.set_programs(Some(vec![p("a"), p("b")]));
        assert_eq!(team.to_describe().len(), 2);
        team.take_described("a", Reply::Protocol(2));
        team.take_described("b", Reply::Failed);
        assert_eq!(
            team.view().header,
            ["a speaks protocol 2; remora knows 1", "b: describe failed"]
        );
        assert!(
            team.to_describe().is_empty(),
            "not asked again until the file changes"
        );
        // The file is read again: a program that stays keeps what it said.
        team.set_programs(Some(vec![p("a")]));
        assert_eq!(team.view().header.len(), 1);
    }

    #[test]
    fn a_login_named_by_two_programs_belongs_to_the_first() {
        let mut team = Team::default();
        let p = |id: &str| Program {
            id: id.into(),
            command: vec![id.into()],
        };
        team.set_programs(Some(vec![p("a"), p("b")]));
        let d = || Reply::Ok(json!({"protocol": 1, "logins": [{"id": "sso", "label": "sso"}]}));
        team.take_described("a", d());
        team.take_described("b", d());
        assert_eq!(team.view().header, ["login sso is named twice; a has it"]);
        assert_eq!(team.login_command("sso").unwrap().0, "a");
    }

    fn items(cells: Value) -> Reply {
        Reply::Ok(json!({"protocol": 1, "items": [
            {"id": "widget.new-header", "worktree": "/w/header", "kind": "switch",
             "title": "widget.new-header", "cells": cells},
            {"id": "m-3", "worktree": "/w/header", "kind": "series", "title": "later"},
            {"id": "stray", "worktree": "/w/other", "kind": "switch", "title": "x", "cells": []}
        ]}))
    }

    fn team_with_items() -> Team {
        let mut team = Team::default();
        team.set_programs(Some(vec![Program {
            id: "acme".into(),
            command: vec!["acme".into()],
        }]));
        team.take_described("acme", Reply::Ok(json!({"protocol": 1})));
        team
    }

    fn words(team: &Team) -> Vec<String> {
        team.view()
            .words
            .get("/w/header")
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn a_switch_says_a_word_only_when_it_changed_since_the_user_looked() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        let at = |t: &str| format!("2026-12-{t}Z");
        let cells = |staging: &str, when: &str| {
            json!([
                {"stage": "test", "state": "on", "changed_at": at("10T08:00:00")},
                {"stage": "staging", "state": staging, "changed_at": at(when)},
                {"stage": "live", "state": "off", "changed_at": at("01T09:00:00")}
            ])
        };
        // A new pin: nothing is new.
        team.take_items("acme", items(cells("off", "11T08:00:00")), &asked);
        assert!(words(&team).is_empty(), "{:?}", words(&team));
        assert!(
            !team.view().words.contains_key("/w/other"),
            "not asked about"
        );
        // Someone turns it on for some users on staging.
        team.take_items("acme", items(cells("some", "17T14:00:00")), &asked);
        assert_eq!(words(&team), ["widget.new-header: staging some"]);
        // The user looks at the worktree: seen.
        team.look(&|w| w == "/w/header");
        assert!(words(&team).is_empty());
        team.take_items("acme", items(cells("some", "17T14:00:00")), &asked);
        assert!(words(&team).is_empty());
    }

    #[test]
    fn a_pinned_switch_is_always_shown_with_every_stage_and_a_failure_as_unknown() {
        use crate::board::Mark;
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        let cells = json!([
            {"stage": "test", "state": "on", "changed_at": "2026-12-10T08:00:00Z"},
            {"stage": "staging", "state": "some", "changed_at": "2026-12-11T08:00:00Z"},
            {"stage": "live", "state": "missing"}
        ]);
        let pins = |team: &Team| {
            team.view()
                .pins
                .get("/w/header")
                .cloned()
                .unwrap_or_default()
        };
        // A new pin: nothing is news, and it shows all the same (#132).
        team.take_items("acme", items(cells.clone()), &asked);
        let shown = pins(&team);
        assert_eq!(shown.len(), 1, "the unknown kind and the stray stay out");
        let marks: Vec<Mark> = shown[0].cells.iter().map(|c| c.mark).collect();
        assert_eq!(marks, [Mark::On, Mark::Some, Mark::Missing]);
        assert_eq!(shown[0].marks(), "\u{25cf}\u{25d0}\u{2013}");
        assert!(!shown[0].news && shown[0].cells.iter().all(|c| !c.news));
        assert!(words(&team).is_empty());
        // The program fails: the pin stays, with nothing known, never its last state.
        team.take_items("acme", Reply::Failed, &asked);
        let shown = pins(&team);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].marks(), "?");
        assert!(shown[0].cells.iter().all(|c| c.mark == Mark::Unknown));
        assert!(
            words(&team).is_empty(),
            "no news before, so no word of news"
        );
    }

    #[test]
    fn a_pinned_switch_marks_news_on_its_own_stage() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        let cells = |when: &str, pending: bool| {
            json!([
                {"stage": "test", "state": "on", "changed_at": "2026-12-10T08:00:00Z"},
                {"stage": "staging", "state": "on", "changed_at": when},
                {"stage": "live", "state": "off", "pending": pending}
            ])
        };
        team.take_items("acme", items(cells("2026-12-11T08:00:00Z", false)), &asked);
        team.take_items("acme", items(cells("2026-12-17T08:00:00Z", true)), &asked);
        let pin = &team.view().pins["/w/header"][0];
        assert!(pin.news);
        let news: Vec<bool> = pin.cells.iter().map(|c| c.news).collect();
        assert_eq!(
            news,
            [false, true, true],
            "changed on staging, a request waits on live"
        );
        team.look(&|w| w == "/w/header");
        let pin = &team.view().pins["/w/header"][0];
        assert!(!pin.cells[1].news, "seen");
        assert!(pin.cells[2].news, "a request waits until it is done");
    }

    /// The replies the author of #135 wrote by hand for kind `alert`.
    fn alert(staging: &str, live: &str, errors: Value) -> Reply {
        let at = match staging {
            "firing" => "2026-12-23T14:00:00Z",
            _ => "2026-12-23T11:20:00Z",
        };
        Reply::Ok(json!({"protocol": 1, "items": [
            {"id": "alerts.widget", "worktree": "/w/header", "kind": "alert",
             "title": "widget alerts", "link": "https://acme.example/alerts?service=widget",
             "cells": [
                {"stage": "test", "state": "quiet"},
                {"stage": "staging", "state": staging, "changed_at": at},
                {"stage": "live", "state": live}
             ]}
        ], "stage_errors": errors}))
    }

    fn marks(team: &Team) -> String {
        team.view().pins["/w/header"][0].marks()
    }

    #[test]
    fn an_alert_that_fires_is_news_until_seen_and_quiet_again_is_only_a_mark() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        team.take_items("acme", alert("quiet", "quiet", json!({})), &asked);
        assert!(words(&team).is_empty(), "quiet is no news");
        assert_eq!(marks(&team), "\u{25cb}\u{25cb}\u{25cb}");
        team.take_items("acme", alert("firing", "quiet", json!({})), &asked);
        assert_eq!(words(&team), ["widget alerts: staging fires"]);
        assert_eq!(
            marks(&team),
            "\u{25cb}\u{25b2}\u{25cb}",
            "its own shape, not on"
        );
        assert!(team.view().pins["/w/header"][0].cells[1].news);
        // Seen: no word, but the mark still says it fires.
        team.look(&|w| w == "/w/header");
        assert!(words(&team).is_empty());
        assert_eq!(marks(&team), "\u{25cb}\u{25b2}\u{25cb}");
        // Quiet again: no news, only the mark.
        team.take_items("acme", alert("quiet", "quiet", json!({})), &asked);
        assert!(words(&team).is_empty());
        assert_eq!(marks(&team), "\u{25cb}\u{25cb}\u{25cb}");
    }

    #[test]
    fn an_alert_firing_when_first_seen_is_news_at_once() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        team.take_items("acme", alert("firing", "quiet", json!({})), &asked);
        assert_eq!(words(&team), ["widget alerts: staging fires"]);
        team.look(&|w| w == "/w/header");
        assert!(words(&team).is_empty());
    }

    #[test]
    fn an_alert_that_cannot_be_read_never_looks_quiet() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        // A stage error on live while staging fires: live shows `?`.
        let errors = || json!({"live": "timeout"});
        team.take_items("acme", alert("firing", "quiet", errors()), &asked);
        team.look(&|w| w == "/w/header");
        assert_eq!(marks(&team), "\u{25cb}\u{25b2}?");
        assert!(words(&team).is_empty(), "live never fired");
        // Staging, which fired, cannot be read now: a word, never quiet.
        let lost = json!({"staging": "timeout"});
        team.take_items("acme", alert("firing", "quiet", lost.clone()), &asked);
        assert_eq!(words(&team), ["widget alerts: ?"]);
        team.take_items("acme", alert("firing", "quiet", lost), &asked);
        assert_eq!(
            words(&team),
            ["widget alerts: ?"],
            "until it can be read again"
        );
        team.take_items("acme", alert("quiet", "quiet", json!({})), &asked);
        assert!(words(&team).is_empty());
        // The whole call fails while it fires: `?` as well.
        team.take_items("acme", alert("firing", "quiet", json!({})), &asked);
        team.look(&|w| w == "/w/header");
        team.take_items("acme", Reply::Failed, &asked);
        assert_eq!(words(&team), ["widget alerts: ?"]);
        assert_eq!(marks(&team), "?");
    }

    #[test]
    fn a_firing_alert_comes_before_a_waiting_request_on_the_heading() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        let reply = |alert_state: &str| {
            Reply::Ok(json!({"protocol": 1, "items": [
                {"id": "widget.new-header", "worktree": "/w/header", "kind": "switch",
                 "title": "widget.new-header", "cells": [
                    {"stage": "staging", "state": "off", "pending": true}]},
                {"id": "alerts.widget", "worktree": "/w/header", "kind": "alert",
                 "title": "widget alerts", "cells": [
                    {"stage": "staging", "state": alert_state,
                     "changed_at": "2026-12-23T14:00:00Z"},
                    {"stage": "live", "state": "on"}]}
            ]}))
        };
        team.take_items("acme", reply("firing"), &asked);
        assert_eq!(
            words(&team),
            [
                "widget alerts: staging fires",
                "widget.new-header: staging request waits"
            ]
        );
        // A switch's word means nothing to an alert: `on` is unknown there.
        assert_eq!(team.view().pins["/w/header"][1].marks(), "\u{25b2}?");
    }

    #[test]
    fn a_waiting_request_comes_first_and_a_failure_says_question_mark_only_where_there_was_news() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        let cells = |pending: bool| {
            json!([
                {"stage": "test", "state": "on", "changed_at": "2026-12-10T08:00:00Z"},
                {"stage": "staging", "state": "off", "pending": pending}
            ])
        };
        team.take_items("acme", items(cells(false)), &asked);
        assert!(words(&team).is_empty());
        team.take_items("acme", items(cells(true)), &asked);
        assert_eq!(words(&team), ["widget.new-header: staging request waits"]);
        // The whole call fails: `?`, not the last word.
        team.take_items("acme", Reply::Failed, &asked);
        assert_eq!(words(&team), ["widget.new-header: ?"]);
        // A stage fails on its own while there was news.
        let mut v = items(cells(true));
        if let Reply::Ok(v) = &mut v {
            v["stage_errors"] = json!({"staging": "timeout"});
        }
        team.take_items("acme", v, &asked);
        assert_eq!(words(&team), ["widget.new-header: ?"]);
        // Nothing to say before, nothing to say now: a failure stays quiet.
        let mut quiet = team_with_items();
        quiet.take_items("acme", items(cells(false)), &asked);
        quiet.take_items("acme", Reply::Failed, &asked);
        assert!(words(&quiet).is_empty());
    }

    #[test]
    fn seen_times_last_across_restarts() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("team-seen");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("team-seen.json");
        let asked = vec!["/w/header".to_string()];
        let cells = |when: &str| json!([{"stage": "live", "state": "on", "changed_at": when}]);
        let start = || {
            let mut team = Team::new(Seen::load(file.clone()));
            team.set_programs(Some(vec![Program {
                id: "acme".into(),
                command: vec!["acme".into()],
            }]));
            team.take_described("acme", Reply::Ok(json!({"protocol": 1})));
            team
        };
        let mut team = start();
        team.take_items("acme", items(cells("2026-12-10T08:00:00Z")), &asked);
        // Changed while remora was not running: still news after the restart.
        let mut team2 = start();
        team2.take_items("acme", items(cells("2026-12-11T08:00:00Z")), &asked);
        assert_eq!(words(&team2), ["widget.new-header: live on"]);
        team2.look(&|_| true);
        let mut team3 = start();
        team3.take_items("acme", items(cells("2026-12-11T08:00:00Z")), &asked);
        assert!(words(&team3).is_empty());
        let _ = &mut team;
    }

    #[test]
    fn the_items_request_says_what_remora_knows() {
        let r = items_request(&[
            (
                "/w/a".into(),
                Some("feat/a".into()),
                Some(json!({"number": 7})),
            ),
            ("/w/b".into(), None, None),
        ]);
        assert_eq!(r["call"], "items");
        assert_eq!(r["worktrees"][0]["pr"]["number"], 7);
        assert!(r["worktrees"][1].get("branch").is_none());
    }

    #[test]
    fn a_pull_request_in_the_request_brings_its_review_thread() {
        let pr = crate::git::Pr::from_short(&json!({"number": 7, "state": "open",
            "repo": "acme/shop", "thread": "https://chat.example.com/t/7"}))
        .unwrap();
        assert_eq!(
            pr_request(&pr),
            json!({"number": 7, "state": "open", "repo": "acme/shop",
                   "thread": "https://chat.example.com/t/7"})
        );
        let bare = crate::git::Pr::from_short(&json!({"number": 8})).unwrap();
        assert_eq!(pr_request(&bare), json!({"number": 8, "state": "open"}));
    }

    fn review(state: &str, at: &str, errors: Value) -> Reply {
        Reply::Ok(json!({"protocol": 1, "items": [
            {"id": "review.acme/shop.7", "worktree": "/w/header", "kind": "review",
             "title": "review", "link": "https://chat.example.com/t/7",
             "state": state, "changed_at": format!("2026-12-24T{at}Z"),
             // A review has no stages: cells and stage errors say nothing about it.
             "cells": [{"stage": "live", "state": "on"}]}
        ], "stage_errors": errors}))
    }

    #[test]
    fn a_review_question_is_news_until_seen_and_again_when_another_comes() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        let now = |team: &Team| team.review("/w/header", None).map(|r| (r.state, r.news));
        // First seen waiting: no news.
        team.take_items("acme", review("waiting", "08:00:00", json!({})), &asked);
        assert_eq!(now(&team), Some((ReviewState::Waiting, false)));
        assert!(words(&team).is_empty() && team.view().pins.is_empty());
        // The reviewer asks: news, whatever the stage errors say.
        let errors = json!({"": "timeout", "live": "timeout"});
        team.take_items("acme", review("asks", "09:48:00", errors), &asked);
        assert_eq!(now(&team), Some((ReviewState::Asks, true)));
        // Looked at: still asks, no longer news.
        team.look(&|w| w == "/w/header");
        assert_eq!(now(&team), Some((ReviewState::Asks, false)));
        team.take_items("acme", review("asks", "09:48:00", json!({})), &asked);
        assert_eq!(now(&team), Some((ReviewState::Asks, false)));
        // Another question: `changed_at` moves, news again.
        team.take_items("acme", review("asks", "10:05:00", json!({})), &asked);
        assert_eq!(now(&team), Some((ReviewState::Asks, true)));
        // A state remora does not know reads as unknown.
        team.take_items("acme", review("on", "10:06:00", json!({})), &asked);
        assert_eq!(now(&team), Some((ReviewState::Unknown, false)));
        // An item for a worktree nobody asked about is left out.
        team.take_items("acme", review("asks", "10:07:00", json!({})), &[]);
        assert_eq!(now(&team), None);
    }

    #[test]
    fn a_program_taken_out_of_the_file_takes_its_review_and_words_along() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        team.take_items("acme", review("points", "08:00:00", json!({})), &asked);
        assert!(team.review("/w/header", None).is_some());
        team.set_programs(Some(vec![]));
        assert_eq!(team.review("/w/header", None), None);
        assert!(team.view().words.is_empty() && team.view().pins.is_empty());
    }

    #[test]
    fn a_review_shows_only_on_the_pull_request_the_request_named() {
        let mut team = team_with_items();
        let asked = [("/w/header".to_string(), Some(7))];
        team.take_items_for("acme", review("asks", "08:00:00", json!({})), &asked);
        let state = |team: &Team, pr| team.review("/w/header", pr).map(|r| r.state);
        assert_eq!(state(&team, Some(7)), Some(ReviewState::Asks));
        // The worktree switched branch: its new pull request has no review yet.
        assert_eq!(state(&team, Some(8)), None);
        assert_eq!(state(&team, None), None);
        // A failed call for #8 is about what was known, #7's review: `?` there only.
        let now = [("/w/header".to_string(), Some(8))];
        team.take_items_for("acme", Reply::Failed, &now);
        assert_eq!(state(&team, Some(7)), Some(ReviewState::Unknown));
        assert_eq!(state(&team, Some(8)), None);
        // The program answers for #8.
        team.take_items_for("acme", review("waiting", "09:00:00", json!({})), &now);
        assert_eq!(state(&team, Some(8)), Some(ReviewState::Waiting));
        assert_eq!(state(&team, Some(7)), None);
    }

    #[test]
    fn programs_are_asked_again_when_a_pull_request_or_its_thread_changes() {
        let at = |pr: Value| asked_again_on(&[("/w/a".into(), Some("feat/a".into()), Some(pr))]);
        let base = at(json!({"number": 7, "state": "open"}));
        assert_ne!(base, at(json!({"number": 8, "state": "open"})));
        assert_ne!(
            base,
            at(json!({"number": 7, "state": "open", "thread": "https://chat.example.com/t/7"}))
        );
        // Other changes wait for the next turn, as before.
        assert_eq!(base, at(json!({"number": 7, "state": "merged"})));
        assert_ne!(base, asked_again_on(&[("/w/a".into(), None, None)]));
    }

    #[test]
    fn a_look_says_whether_anything_was_new() {
        let mut team = team_with_items();
        let asked = vec!["/w/header".to_string()];
        team.take_items("acme", review("asks", "08:00:00", json!({})), &asked);
        assert!(team.look(&|w| w == "/w/header"));
        assert!(!team.look(&|w| w == "/w/header"), "seen already");
        assert!(!team.look(&|w| w == "/w/other"));
    }

    #[test]
    fn a_question_seen_before_remora_started_again_is_no_news() {
        let file = std::env::temp_dir().join(format!("remora-seen-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let asked = vec!["/w/header".to_string()];
        let mut team = Team::new(Seen::load(file.clone()));
        team.set_programs(team_with_items().programs().into());
        team.take_described("acme", Reply::Ok(json!({"protocol": 1})));
        team.take_items("acme", review("asks", "09:48:00", json!({})), &asked);
        team.look(&|w| w == "/w/header");
        let mut again = Team::new(Seen::load(file.clone()));
        again.set_programs(team.programs().into());
        again.take_described("acme", Reply::Ok(json!({"protocol": 1})));
        again.take_items("acme", review("asks", "09:48:00", json!({})), &asked);
        assert_eq!(again.review("/w/header", None).map(|r| r.news), Some(false));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn spans_read_as_minutes_and_hours() {
        assert_eq!(span(2400), "40m");
        assert_eq!(span(30), "1m");
        assert_eq!(span(3600), "1h");
        assert_eq!(span(5400), "1h 30m");
    }
}
