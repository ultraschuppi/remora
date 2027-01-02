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
//! number 3                  the user gave this terminal the key 3 (#185)
//! shell                     it is the user's shell, not a program of its own: ended in
//!                           front of the user who did not type, it stays (#189)
//! $+500                     the program ends
//! %+500 {"number":12,"state":"open","checks":"passing","review":"approved"}
//!                           the pull request of its branch, as a lookup would find it;
//!                           for scripts also `"base":"feat/cart"`, `"comments":4` and
//!                           `"counts":{"passed":2,"failed":0,"pending":1}`
//! !+0 interrupted           the session was restored with its last turn cut off
//! !+0 cost 1.42             what the agent cost so far, in dollars (`cost unknown`: it
//!                           could not be read); shown as with `remora costs on`
//! !+0 review asks new       what a team program says of its pull request's review:
//!                           waiting, points, asks, done or unknown, `new` while the user
//!                           has not looked; `review none` for no word from a program
//! worktree docs-site main   a worktree with no terminal (optional: branch, then a pull
//!                           request as above)
//! making docs-site fetching origin
//!                           that worktree is still being made, in this step, from time 0
//! removal docs-site file .env
//!                           what a plan to remove that worktree (`D`) says, instead of
//!                           what git would: `last ID DAYS SUBJECT`, `unpushed N`, `file NAME`,
//!                           `folder NAME BYTES`, `link NAME`, `total BYTES`, `point TEXT`,
//!                           `against TEXT`; one per line
//! listed fix | feat/fix | ~/src/shop-wt | 34 d | #41 merged | 2.4 GB | could go
//!                           a row of the list of worktrees that could go (`W`), instead of
//!                           what git would say: name, branch, the folder it lives under,
//!                           idle, pull request, size (`-` for none), then `could go` or the
//!                           first reason against it
//! other old-spike spike/x  a worktree of the repository that is not on the board (optional:
//!                           its branch); find offers it
//! launcher {"label":"Help","match":"https://chat.example.com/t/","prompt":"/thread-helper {url}"}
//!                           a launcher for `l`, as in `launchers.json`
//! default-model opus        what `default` means in every worktree, as if a settings
//!                           file said so; `last claude-sonnet-5-5` as if only seen in
//!                           the newest conversation, `none` for nothing found
//! update behind 3           what remora knows about a newer remora of itself: `behind N`
//!                           commits, `running TEXT`, `ready COMMIT` or `failed TEXT`;
//!                           with auto update `waiting COMMIT`, `paused WHY`, and
//!                           `restarting COMMIT` (the warning before the restart, from
//!                           time 0; a scenario never restarts anything)
//! team {"header":["acme sso login ends in 40m: remora login acme-sso"],"words":{"header":["widget.x: staging some"]}}
//!                           what team programs say, in place of asking any: header
//!                           lines, and words for worktrees by their name; `pins`
//!                           gives a worktree's pinned items as `docs/team-programs.md`
//!                           shows them: `{"id","title","news","cells":[{"stage",
//!                           "state","news"}]}`
//! ```
//!
//! Times work the same for all three kinds of line. Escapes in output text: `\e` (ESC),
//! `\n` (new line, sent as CR LF), `\r`, `\t`, `\\`, `\xNN`.

use std::sync::Arc;
use std::time::Duration;

use crate::git::{Pr, ReviewState, TeamReview};
use crate::hub::Hub;
use crate::session::Session;

#[derive(Clone)]
pub enum Event {
    Output(Vec<u8>),
    /// The JSON an agent hook passes on.
    Hook(String),
    Pr(Box<Option<Pr>>),
    /// Restored by remora with its last turn cut off.
    Interrupted,
    /// What the agent cost so far, in micro-dollars.
    Cost(Option<u64>),
    /// What a team program says of the review of its pull request.
    Review(Option<TeamReview>),
    End,
}

pub struct Script {
    pub name: String,
    pub cols: u16,
    pub rows: u16,
    /// (milliseconds from the start, what happens)
    pub events: Vec<(u64, Event)>,
    /// The branch its work is on, when the scenario says.
    pub branch: Option<String>,
    /// What its processes burn, as if measured long enough: `busy PERCENT`.
    pub busy: Option<u32>,
    /// Its conversation runs in a process outside remora: `outside PID`.
    pub outside: Option<u32>,
    /// The key the user gave it, 0 to 9: `number N` (#185).
    pub number: Option<u8>,
    /// The user's shell rather than a program of its own: `shell` (#189).
    pub shell: bool,
}

pub struct Scenario {
    pub scripts: Vec<Script>,
    /// Worktrees with no terminal: name, branch, pull request.
    pub worktrees: Vec<(String, Option<String>, Option<Pr>)>,
    /// Why a tile without a terminal stays, by worktree name: `kept NAME WORDS`.
    pub kept: Vec<(String, String)>,
    /// Worktrees still being made, by name: `making NAME STEP`.
    pub making: Vec<(String, String)>,
    /// What a plan to remove a worktree says, by name: `removal NAME WHAT ...`.
    pub removals: Vec<(String, String)>,
    /// The list of worktrees that could go, row by row: `listed NAME | ... | WHY`.
    pub listed: Vec<crate::board::WorktreeRow>,
    /// remora's own load, a second each, oldest first: `load CPU MB [PAINT_MS]`.
    pub load: Vec<crate::resources::Bucket>,
    /// Worktrees that came from another: child, parent.
    pub nested: Vec<(String, String)>,
    /// Worktrees off the board: name, branch.
    pub others: Vec<(String, Option<String>)>,
    /// Launchers for `l`.
    pub launchers: Vec<crate::board::Launcher>,
    /// What `default` means everywhere, made up (`default-model`).
    pub default_model: Option<crate::model::Resolved>,
    /// Where updating remora itself stands, when the scenario says.
    pub update: Option<crate::hub::Update>,
    /// What team programs say, when the scenario says (words by worktree name).
    pub team: Option<crate::board::TeamView>,
    /// The header shows the warning before a restart, as from time 0.
    pub countdown: bool,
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

fn pr_from(json: &str) -> Result<Pr, String> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|v| Pr::from_short(&v))
        .ok_or(format!("bad pull request {json}"))
}

fn apply(session: &Session, event: &Event) {
    match event {
        Event::Output(bytes) => session.feed(bytes),
        Event::Hook(json) => session.hook(json),
        Event::Pr(pr) => session.set_pr((**pr).clone()),
        Event::Interrupted => session.mark_interrupted(),
        Event::Cost(micro) => session.set_cost(*micro),
        Event::Review(review) => {
            session.set_review(*review);
        }
        Event::End => session.end(),
    }
}

impl Scenario {
    pub fn parse(text: &str) -> Result<Scenario, String> {
        let mut scripts: Vec<Script> = Vec::new();
        let mut worktrees = Vec::new();
        let mut kept = Vec::new();
        let mut making = Vec::new();
        let mut removals = Vec::new();
        let mut listed = Vec::new();
        let mut load = Vec::new();
        let mut nested = Vec::new();
        let mut update = None;
        let mut team = None;
        let mut countdown = false;
        let mut others = Vec::new();
        let mut default_model = None;
        let mut launchers = Vec::new();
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
                    branch: None,
                    busy: None,
                    outside: None,
                    number: None,
                    shell: false,
                });
                continue;
            }
            if line.trim() == "shell" {
                let script = scripts
                    .last_mut()
                    .ok_or_else(|| err("shell before any session".into()))?;
                script.shell = true;
                continue;
            }
            if let Some(branch) = line.strip_prefix("branch ") {
                let script = scripts
                    .last_mut()
                    .ok_or_else(|| err("branch before any session".into()))?;
                script.branch = Some(branch.trim().to_string());
                continue;
            }
            if let Some(rest) = line.strip_prefix("under ") {
                // `under CHILD PARENT`: one worktree came from another.
                let mut names = rest.split_whitespace();
                match (names.next(), names.next()) {
                    (Some(child), Some(parent)) => {
                        nested.push((child.to_string(), parent.to_string()))
                    }
                    _ => return Err(err("expected `under CHILD PARENT`".into())),
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("busy ") {
                let script = scripts
                    .last_mut()
                    .ok_or_else(|| err("busy before any session".into()))?;
                script.busy = Some(
                    rest.trim()
                        .parse()
                        .map_err(|_| err("expected `busy PERCENT`".into()))?,
                );
                continue;
            }
            if let Some(rest) = line.strip_prefix("outside ") {
                let script = scripts
                    .last_mut()
                    .ok_or_else(|| err("outside before any session".into()))?;
                script.outside = Some(
                    rest.trim()
                        .parse()
                        .map_err(|_| err("expected `outside PID`".into()))?,
                );
                continue;
            }
            if let Some(rest) = line.strip_prefix("number ") {
                let script = scripts
                    .last_mut()
                    .ok_or_else(|| err("number before any session".into()))?;
                let number = rest.trim().parse::<u8>().ok().filter(|n| *n <= 9);
                script.number = Some(number.ok_or_else(|| err("expected `number 0-9`".into()))?);
                continue;
            }
            if let Some(rest) = line.strip_prefix("load ") {
                let n: Vec<f32> = rest
                    .split_whitespace()
                    .map(|w| w.parse::<f32>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| err("expected `load CPU MB [PAINT_MS]`".into()))?;
                match n[..] {
                    [cpu, mb] | [cpu, mb, _] => load.push(crate::resources::Bucket {
                        cpu,
                        rss_mb: mb as u64,
                        paint_ms: n.get(2).copied(),
                    }),
                    _ => return Err(err("expected `load CPU MB [PAINT_MS]`".into())),
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("listed ") {
                let cells: Vec<&str> = rest.split('|').map(str::trim).collect();
                let &[name, branch, under, idle, pr, size, why] = cells.as_slice() else {
                    return Err(err(
                        "expected `listed NAME | BRANCH | UNDER | IDLE | PR | SIZE | WHY`".into(),
                    ));
                };
                listed.push(listed_row(name, branch, under, idle, pr, size, why));
                continue;
            }
            if let Some(rest) = line.strip_prefix("removal ") {
                let known = [
                    "last ",
                    "unpushed ",
                    "file ",
                    "folder ",
                    "link ",
                    "total ",
                    "point ",
                    "against ",
                ];
                match rest.split_once(' ') {
                    Some((name, what)) if known.iter().any(|k| what.starts_with(k)) => {
                        removals.push((name.to_string(), what.to_string()))
                    }
                    _ => return Err(err("expected `removal NAME last|unpushed|file|folder|link|total|point|against ...`".into())),
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("making ") {
                let (name, step) = rest
                    .split_once(' ')
                    .ok_or(err("expected `making NAME STEP`".into()))?;
                making.push((name.to_string(), step.to_string()));
                continue;
            }
            if let Some(rest) = line.strip_prefix("kept ") {
                let (name, why) = rest
                    .split_once(' ')
                    .ok_or(err("expected `kept NAME WORDS`".into()))?;
                kept.push((name.to_string(), why.to_string()));
                continue;
            }
            if let Some(rest) = line.strip_prefix("other ") {
                let mut words = rest.split_whitespace();
                let name = words.next().unwrap_or("").to_string();
                others.push((name, words.next().map(str::to_string)));
                continue;
            }
            if let Some(rest) = line.strip_prefix("default-model ") {
                use crate::model::Resolved;
                let rest = rest.trim();
                default_model = Some(match rest.strip_prefix("last ") {
                    _ if rest == "none" => Resolved::Unknown,
                    Some(m) => Resolved::Last(m.trim().to_string()),
                    None => Resolved::Set(rest.to_string()),
                });
                continue;
            }
            if let Some(json) = line.strip_prefix("launcher ") {
                let value: serde_json::Value =
                    serde_json::from_str(json).map_err(|e| err(e.to_string()))?;
                let mut one = crate::board::Launcher::parse_all(&serde_json::json!([value]));
                launchers.push(one.pop().ok_or_else(|| err("not a launcher".into()))?);
                continue;
            }
            if let Some(rest) = line.strip_prefix("team ") {
                let value: serde_json::Value =
                    serde_json::from_str(rest).map_err(|e| err(format!("team: {e}")))?;
                team = Some(crate::board::TeamView::from_json(&value));
                continue;
            }
            if let Some(rest) = line.strip_prefix("update ") {
                use crate::hub::Update;
                let (kind, text) = rest.split_once(' ').unwrap_or((rest, ""));
                update = Some(match kind {
                    "behind" => Update::Behind(
                        text.trim()
                            .parse()
                            .map_err(|_| err("expected `update behind N`".into()))?,
                    ),
                    "running" => Update::Running(text.into()),
                    "ready" => Update::Ready(text.into()),
                    "failed" => Update::Failed(text.into()),
                    "waiting" => Update::Waiting(text.into()),
                    "paused" => Update::Paused(text.into()),
                    "restarting" => {
                        countdown = true;
                        Update::Waiting(text.into())
                    }
                    _ => return Err(err(
                        "expected `update behind|running|ready|failed|waiting|paused|restarting`"
                            .into(),
                    )),
                });
                continue;
            }
            if let Some(rest) = line.strip_prefix("worktree ") {
                let mut parts = rest.splitn(3, ' ');
                let name = parts.next().unwrap_or("").to_string();
                let branch = parts.next().map(str::to_string);
                let pr = match parts.next() {
                    Some(json) => Some(pr_from(json).map_err(err)?),
                    None => None,
                };
                worktrees.push((name, branch, pr));
                continue;
            }
            let kind = line.chars().next().unwrap_or(' ');
            if !"@^$%!".contains(kind) {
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
                '%' => Event::Pr(Box::new(Some(pr_from(text).map_err(err)?))),
                '!' if text.trim() == "interrupted" => Event::Interrupted,
                '!' if text.starts_with("review ") => {
                    let words: Vec<&str> = text.split_whitespace().skip(1).collect();
                    let state = match words.first().copied() {
                        Some("none") => None,
                        Some(w @ ("waiting" | "points" | "asks" | "done" | "unknown")) => {
                            Some(ReviewState::parse(Some(w)))
                        }
                        _ => return Err(err("expected `!TIME review asks [new]`".into())),
                    };
                    let news = match words.get(1..).unwrap_or_default() {
                        [] => false,
                        ["new"] => true,
                        _ => return Err(err("expected `!TIME review asks [new]`".into())),
                    };
                    Event::Review(state.map(|state| TeamReview { state, news }))
                }
                '!' => match text.trim().strip_prefix("cost ") {
                    Some("unknown") => Event::Cost(None),
                    Some(usd) => match usd.parse::<f64>() {
                        Ok(usd) => Event::Cost(Some((usd * 1e6).round() as u64)),
                        Err(_) => return Err(err("expected `!TIME cost 1.42`".into())),
                    },
                    None => {
                        return Err(err(
                            "expected `!TIME interrupted` or `!TIME cost 1.42`".into()
                        ))
                    }
                },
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
        if scripts.is_empty() && worktrees.is_empty() {
            return Err("the scenario has no session and no worktree".into());
        }
        Ok(Scenario {
            scripts,
            worktrees,
            kept,
            making,
            removals,
            listed,
            load,
            nested,
            update,
            team,
            countdown,
            others,
            launchers,
            default_model,
        })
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
            if let Some(branch) = &script.branch {
                session.state_branch(branch);
            }
            if script.shell {
                session.set_kind(crate::session::Kind::Shell);
            }
            session.set_busy(script.busy);
            session.set_outside(script.outside);
            if let Some(number) = script.number {
                let _ = hub.give_number(session.id, number);
            }
            for (at, event) in &script.events {
                all.push((*at, session.clone(), event.clone()));
            }
        }
        for bucket in &self.load {
            hub.push_load(*bucket);
        }
        let folder = |name: &str| std::path::PathBuf::from(format!("/home/me/src/shop-wt/{name}"));
        for (child, parent) in &self.nested {
            hub.set_parent(&folder(child), &folder(parent));
        }
        for (name, branch, pr) in &self.worktrees {
            let dir = std::path::PathBuf::from(format!("/home/me/src/shop-wt/{name}"));
            let tile = hub.add_dormant(&dir, branch.as_deref());
            tile.set_pr(pr.clone());
            let why = self.kept.iter().find(|(n, _)| n == name);
            tile.set_kept(why.map(|(_, why)| why.clone()));
            if let Some((_, step)) = self.making.iter().find(|(n, _)| n == name) {
                tile.set_making(Some(step));
            }
            let said: Vec<&str> = self
                .removals
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, w)| w.as_str())
                .collect();
            if !said.is_empty() {
                let (plan, sizes) = staged_removal(&dir, branch.as_deref(), &said);
                hub.stage_removal(plan, sizes);
            }
        }
        if !self.listed.is_empty() {
            let could = self.listed.iter().filter(|r| r.against.is_none()).count();
            hub.stage_worktree_list(crate::board::WorktreesView {
                rows: self.listed.clone(),
                head: format!(
                    "{} worktrees in 1 repository: {could} could go",
                    self.listed.len()
                ),
                busy: None,
            });
        }
        hub.set_others(
            self.others
                .iter()
                .map(|(name, branch)| (folder(name), branch.clone()))
                .collect(),
        );
        hub.set_launchers(self.launchers.clone());
        hub.set_default_model(self.default_model.clone());
        if let Some(update) = &self.update {
            hub.set_update(update.clone());
        }
        if let Some(team) = &self.team {
            let words = team
                .words
                .iter()
                .map(|(name, w)| (crate::hub::group_key(&folder(name)), w.clone()))
                .collect();
            let pins = team
                .pins
                .iter()
                .map(|(name, p)| (crate::hub::group_key(&folder(name)), p.clone()))
                .collect();
            hub.show_team(crate::board::TeamView {
                header: team.header.clone(),
                words,
                pins,
            });
        }
        if self.countdown {
            hub.show_countdown(0);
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
                    hub.regroup();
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
        hub.regroup();
    }
}

/// A row of the list of worktrees that could go, as a scenario states it (`listed`). `-`
/// is an empty cell. Its folder is where `removal NAME` stages a plan for `shop-wt` names.
fn listed_row(
    name: &str,
    branch: &str,
    under: &str,
    idle: &str,
    pr: &str,
    size: &str,
    why: &str,
) -> crate::board::WorktreeRow {
    let cell = |c: &str| {
        if c == "-" {
            String::new()
        } else {
            c.to_string()
        }
    };
    let parent = match under.strip_prefix("~/") {
        Some(rest) => format!("/home/me/{rest}"),
        None => format!("/home/me/src/{under}"),
    };
    crate::board::WorktreeRow {
        path: format!("{parent}/{name}"),
        name: name.to_string(),
        branch: cell(branch),
        under: under.to_string(),
        idle: cell(idle),
        pr: cell(pr),
        size: cell(size),
        against: (why != "could go").then(|| why.to_string()),
        read: true,
    }
}
/// The plan to remove a worktree that a scenario states (`removal NAME ...`), as if git
/// had said it: for shots of the plan, which has no real worktree to read.
fn staged_removal(
    dir: &std::path::Path,
    branch: Option<&str>,
    said: &[&str],
) -> (crate::hub::RemovalPlan, crate::git::Sizes) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut facts = crate::git::Facts {
        spelled: dir.display().to_string(),
        main: "/home/me/src/shop".into(),
        head: "4f2c9e1d".repeat(5),
        branch: branch.map(str::to_string),
        last: ("4f2c9e1".into(), now, String::new()),
        unpushed: Some(0),
        files: Vec::new(),
        folders: Vec::new(),
        links: Vec::new(),
        against: Vec::new(),
    };
    let (mut against, mut points) = (Vec::new(), Vec::new());
    let mut sizes = crate::git::Sizes::default();
    for line in said {
        let (what, rest) = line.split_once(' ').unwrap_or((line, ""));
        match what {
            "last" => {
                let mut parts = rest.splitn(3, ' ');
                let id = parts.next().unwrap_or("").to_string();
                let days: u64 = parts.next().and_then(|d| d.parse().ok()).unwrap_or(0);
                let subject = parts.next().unwrap_or("").to_string();
                facts.last = (id, now.saturating_sub(days * 86400), subject);
            }
            "unpushed" => facts.unpushed = rest.parse().ok(),
            "file" => facts.files.push(rest.to_string()),
            "folder" => {
                let (name, bytes) = rest.split_once(' ').unwrap_or((rest, ""));
                facts.folders.push(name.to_string());
                sizes.folders.push(bytes.parse().ok());
            }
            "link" => facts.links.push(rest.to_string()),
            "total" => sizes.total = rest.parse().ok(),
            "point" => points.push(rest.to_string()),
            _ => against.push(rest.to_string()),
        }
    }
    // As if all it holds was read: a scenario's plan waits for nothing.
    sizes.done = true;
    let plan = crate::hub::RemovalPlan {
        dir: dir.to_path_buf(),
        facts: Some(facts),
        against,
        points,
    };
    (plan, sizes)
}
