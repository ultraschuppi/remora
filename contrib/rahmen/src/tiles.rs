//! From remora's list to rahmen's tiles. Nothing here touches the network or the clock:
//! the same list gives the same tiles, so a tile is only sent again when it changed.
//!
//! What leaves the machine: names of worktrees and branches, for a terminal outside a
//! repository its folder's name, states, pull request numbers and counts, times. Never
//! a terminal's title, and of its note only which of the words in `why` it stands for: a
//! note can carry text from a conversation.

use std::collections::HashMap;

use serde_json::{json, Value};

/// How the tiles are to look and what they may say.
#[derive(Clone, Debug)]
pub struct Look {
    /// Keys are `<prefix>.turn`, `.working` and `.prs`.
    pub prefix: String,
    /// Lines as plain text, for a rahmen that does not know lines with cells yet.
    pub plain: bool,
    /// Initials in place of the names of worktrees and branches.
    pub short: bool,
    /// How many lines a list gets at most. rahmen cuts what its tile cannot show.
    pub lines: usize,
    /// After this long without a delivery rahmen shows a tile as old.
    pub valid_minutes: u32,
}

impl Default for Look {
    fn default() -> Look {
        Look {
            prefix: "remora".into(),
            plain: false,
            short: false,
            lines: 16,
            valid_minutes: 15,
        }
    }
}

/// A rahmen that knows only plain lines keeps this many and cuts the rest without a word.
const PLAIN_LINES: usize = 8;

/// An agent that works without a report or output for this long may hang. remora itself
/// says "quiet" from 5 minutes on, which a long build reaches too.
const QUIET_MINUTES: u64 = 20;

/// Since when each line of "Your turn" stands there, as text, by its id (`turn_ids`).
/// A line that is missing here is shown without a time.
pub type Times = HashMap<String, String>;

/// One tile as rahmen takes it: `PUT /api/tiles/<key>` with `body`.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub key: String,
    pub body: Value,
}

/// A terminal's state, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    NeedsYou,
    Unseen,
    Working,
    /// Idle, ended, a worktree without a terminal, and any word a later remora adds.
    Idle,
}

impl State {
    fn parse(word: &str) -> State {
        match word {
            "needs-you" => State::NeedsYou,
            "unseen" => State::Unseen,
            "working" => State::Working,
            _ => State::Idle,
        }
    }
}

/// Why an agent waits, from remora's note: one of these words and never the note itself,
/// so that nothing a later remora writes there leaves the machine.
fn why(note: &str) -> &'static str {
    match note {
        "question" => "question",
        "plan" => "plan",
        "input" => "input",
        "interrupted" => "cut off",
        "stopped with an error" => "error",
        _ if note.starts_with("permission") => "allow?",
        _ => "waits",
    }
}

/// Whether the note of a working agent says that nothing came from it for a long time
/// (`quiet 25m`, also after the name of a tool).
fn long_quiet(note: &str) -> bool {
    note.rsplit_once("quiet ")
        .and_then(|(_, time)| time.strip_suffix('m')?.parse::<u64>().ok())
        .is_some_and(|minutes| minutes >= QUIET_MINUTES)
}

#[derive(Clone, Copy, Debug)]
struct Terminal {
    state: State,
    why: &'static str,
    quiet: bool,
    /// Its last turn ended, but something it started still runs.
    background: bool,
}

/// A pull request as `remora ctl list --json` gives it under `pr`.
#[derive(Clone, Debug)]
struct Pr {
    number: u64,
    repo: Option<String>,
    draft: bool,
    checks: String,
    failed: u64,
    pending: u64,
    review: String,
    conflict: bool,
    ready: bool,
    auto_merge: bool,
    base: Option<String>,
    turn: Option<String>,
    /// The branch it is of: the worktree's.
    branch: Option<String>,
}

/// A worktree on remora's board with its terminals.
#[derive(Clone, Debug)]
struct Worktree {
    key: String,
    name: String,
    /// A worktree without a terminal has none.
    terminals: Vec<Terminal>,
    /// Open or draft only.
    pr: Option<Pr>,
}

impl Worktree {
    fn state(&self) -> State {
        let states = self.terminals.iter().map(|t| t.state);
        states.min().unwrap_or(State::Idle)
    }

    fn in_state(&self, state: State) -> impl Iterator<Item = &Terminal> {
        self.terminals.iter().filter(move |t| t.state == state)
    }

    fn name(&self, look: &Look) -> String {
        match look.short {
            true => initials(&self.name),
            false => self.name.clone(),
        }
    }
}

fn worktrees(list: &Value) -> Vec<Worktree> {
    let mut all: Vec<Worktree> = Vec::new();
    for s in list["sessions"].as_array().into_iter().flatten() {
        let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(str::to_string);
        let group = &s["group"];
        let key = group["key"].as_str().unwrap_or("").to_string();
        let at = match all.iter().position(|w| w.key == key) {
            Some(at) => at,
            None => {
                all.push(Worktree {
                    key,
                    name: text(&group["name"]).unwrap_or_else(|| "elsewhere".into()),
                    terminals: Vec::new(),
                    pr: None,
                });
                all.len() - 1
            }
        };
        let note = s["note"].as_str().unwrap_or("");
        all[at].terminals.push(Terminal {
            state: State::parse(s["state"].as_str().unwrap_or("")),
            why: why(note),
            quiet: long_quiet(note),
            background: s["background"].as_bool().unwrap_or(false),
        });
        let pr = &s["pr"];
        let open = matches!(pr["state"].as_str(), Some("open" | "draft"));
        if let Some(number) = pr["number"].as_u64().filter(|_| open) {
            let flag = |key: &str| pr[key].as_bool().unwrap_or(false);
            all[at].pr = Some(Pr {
                number,
                repo: text(&pr["repo"]),
                draft: pr["state"] == "draft",
                checks: pr["checks"].as_str().unwrap_or("none").to_string(),
                failed: pr["counts"]["failed"].as_u64().unwrap_or(0),
                pending: pr["counts"]["pending"].as_u64().unwrap_or(0),
                review: pr["review"].as_str().unwrap_or("none").to_string(),
                conflict: flag("conflict"),
                ready: flag("ready"),
                auto_merge: flag("auto_merge"),
                base: text(&pr["base"]),
                turn: text(&pr["turn"]),
                branch: text(&group["branch"]),
            });
        }
    }
    all
}

/// Initials of a name's words: `list-pr-fields` → `lpf`, `feat/cart` → `fc`.
fn initials(name: &str) -> String {
    let short: String = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| word.chars().next())
        .collect();
    if short.is_empty() {
        "?".into()
    } else {
        short
    }
}

/// A branch without its kind: `feat/cart` → `cart`.
fn leaf(branch: &str) -> &str {
    branch.rsplit('/').next().unwrap_or(branch)
}

/// One cell of a line: a mark, a short value, or both.
#[derive(Clone, Debug, Default, PartialEq)]
struct Cell {
    state: Option<&'static str>,
    value: String,
}

impl Cell {
    fn new(state: Option<&'static str>, value: impl Into<String>) -> Cell {
        Cell {
            state,
            value: value.into(),
        }
    }

    /// Most urgent first.
    fn rank(&self) -> u8 {
        match self.state {
            Some("problem") => 0,
            Some("warning") => 1,
            Some("busy") => 2,
            Some("ok") => 3,
            _ => 4,
        }
    }

    fn to_json(&self) -> Value {
        let mut v = json!({});
        if let Some(state) = self.state {
            v["state"] = json!(state);
        }
        // rahmen takes at most 8 characters.
        let value: String = self.value.chars().take(8).collect();
        if !value.is_empty() {
            v["value"] = json!(value);
        }
        v
    }
}

/// One line of a list, before it is written for a rahmen that knows cells or not.
#[derive(Clone, Debug, Default, PartialEq)]
struct Line {
    text: String,
    cells: Vec<Cell>,
    indent: u8,
}

impl Line {
    fn text(text: impl Into<String>) -> Line {
        Line {
            text: text.into(),
            ..Line::default()
        }
    }

    fn to_json(&self, plain: bool) -> Value {
        // rahmen takes 160 characters a line; a name is far from that.
        let cut = |t: &str| t.chars().take(160).collect::<String>();
        if plain {
            // Plain lines have no marks: every cell but one says in words what it means.
            let word = |c: &Cell| match (c.state, c.value.as_str()) {
                (Some("busy"), "") => "working".to_string(),
                (_, value) => value.to_string(),
            };
            let said: Vec<String> = self.cells.iter().map(word).collect();
            let said: Vec<&str> = said
                .iter()
                .map(String::as_str)
                .filter(|v| !v.is_empty())
                .collect();
            // rahmen takes spaces off the start of a line, so an indent has to be a sign.
            let lead = match self.indent {
                0 => String::new(),
                n => format!("{} ", "-".repeat(n as usize)),
            };
            return json!(cut(&match said.is_empty() {
                true => format!("{lead}{}", self.text),
                false => format!("{lead}{}: {}", self.text, said.join(", ")),
            }));
        }
        let mut v = json!({ "text": cut(&self.text) });
        if !self.cells.is_empty() {
            v["cells"] = self.cells.iter().take(3).map(Cell::to_json).collect();
        }
        if self.indent > 0 {
            v["indent"] = json!(self.indent.min(2));
        }
        v
    }
}

/// A list as a tile. How many there are stands in the label, so it is right however many
/// lines the panel has room for; the panel itself says how many it left out.
fn list_tile(key: &str, label: String, lines: Vec<Line>, summary: String, look: &Look) -> Tile {
    let lines: Vec<Value> = fit(lines, look.lines)
        .iter()
        .map(|l| l.to_json(look.plain))
        .collect();
    let mut body = json!({
        "kind": "list", "label": label, "lines": lines,
        "valid_minutes": look.valid_minutes,
    });
    if !look.plain {
        body["summary"] = json!(summary.chars().take(60).collect::<String>());
    }
    Tile {
        key: format!("{}.{key}", look.prefix),
        body,
    }
}

/// Keeps a list within `max` lines; only then the last one says what is left out.
fn fit(mut lines: Vec<Line>, max: usize) -> Vec<Line> {
    let max = max.max(2);
    if lines.len() > max {
        let left = lines.len() - (max - 1);
        lines.truncate(max - 1);
        lines.push(Line::text(format!("+ {left} more")));
    }
    lines
}

/// Whose move an open pull request is, as far as its state says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    /// Nobody's in particular.
    None,
    /// An agent could go on with it: the user's only when none does.
    Agent,
    /// Only a person can.
    Person,
}

/// The most pressing thing about a pull request, and whose move it is: remora's own short
/// badge in its order, but a question to a person comes first. It alone puts the pull
/// request into "Your turn" whoever is at work, so it has to be the reason given there.
/// Red stays with an agent that waits.
fn pr_says(pr: &Pr) -> (Cell, Move) {
    let counted = |n: u64, word: &str, without: &str| match n {
        0 => without.to_string(),
        n => format!("{n} {word}"),
    };
    let cell = |state, value: &str| Cell::new(state, value);
    let approved = pr.review == "approved" || pr.ready;
    match pr.turn.as_deref() {
        Some("asks") => (cell(Some("warning"), "asks you"), Move::Person),
        _ if pr.conflict => (cell(Some("warning"), "conflict"), Move::Agent),
        _ if pr.review == "changes" => (cell(Some("warning"), "changes"), Move::Agent),
        _ if pr.checks == "failing" => {
            let said = counted(pr.failed, "fail", "failing");
            (Cell::new(Some("warning"), said), Move::Agent)
        }
        _ if pr.checks == "pending" => {
            let said = counted(pr.pending, "left", "running");
            (Cell::new(Some("busy"), said), Move::None)
        }
        _ if pr.draft => (cell(None, "draft"), Move::None),
        _ if pr.auto_merge => (cell(None, "auto"), Move::None),
        _ if approved && pr.checks == "passing" => (cell(Some("ok"), "merge"), Move::Person),
        _ if approved => (cell(Some("ok"), "approved"), Move::None),
        Some("points") => (cell(None, "points"), Move::None),
        Some("waiting") => (cell(None, "review"), Move::None),
        _ if pr.checks == "passing" => (cell(Some("ok"), "passed"), Move::None),
        _ => (Cell::default(), Move::None),
    }
}

/// Everything on the board, sorted by whose move it is.
struct Board {
    all: Vec<Worktree>,
    /// Each open pull request once, and whether it is one for "Your turn".
    prs: Vec<(Pr, bool)>,
    /// Whether remora says of every terminal if it knows a pull request.
    told: bool,
}

/// One line of "Your turn".
struct Turn {
    /// Names the line and its reason between two looks at the board.
    id: String,
    rank: u8,
    text: String,
    cell: Cell,
}

impl Board {
    fn of(list: &Value) -> Board {
        let all = worktrees(list);
        let mut prs: Vec<(Pr, bool)> = Vec::new();
        // The same pull request can show in several worktrees: once is enough.
        let same = |a: &Pr, b: &Pr| a.number == b.number && a.repo == b.repo;
        for pr in all.iter().filter_map(|w| w.pr.as_ref()) {
            if prs.iter().any(|(p, _)| same(p, pr)) {
                continue;
            }
            // A worktree with an agent at work, or one that has its own line there already.
            let taken = all
                .iter()
                .filter(|w| w.pr.as_ref().is_some_and(|p| same(p, pr)))
                .any(|w| w.state() != State::Idle);
            let yours = match pr_says(pr).1 {
                // A question to a person is one, whoever else is at work.
                _ if pr.turn.as_deref() == Some("asks") => true,
                Move::None => false,
                Move::Person => !taken,
                // A draft is not done yet, and its red checks are no news.
                Move::Agent => !taken && !pr.draft,
            };
            prs.push((pr.clone(), yours));
        }
        // A remora from before `pr` leaves the key out; one that knows of none says null.
        let told = list["sessions"]
            .as_array()
            .is_some_and(|all| all.iter().all(|s| s.get("pr").is_some()));
        Board { all, prs, told }
    }

    /// What waits for the user, most urgent first and else in the board's order.
    fn turns(&self, look: &Look) -> Vec<Turn> {
        let mut turns = Vec::new();
        for w in &self.all {
            let (rank, cell) = match w.state() {
                State::NeedsYou => {
                    let why = w
                        .in_state(State::NeedsYou)
                        .next()
                        .map_or("waits", |t| t.why);
                    (0, Cell::new(Some("problem"), why))
                }
                // Seen by nobody yet. What still runs may go on by itself, or be a server
                // that never ends: so it is said, but the line stays.
                State::Unseen if w.in_state(State::Unseen).all(|t| t.background) => {
                    (3, Cell::new(Some("warning"), "done +bg"))
                }
                State::Unseen => (2, Cell::new(Some("warning"), "done")),
                _ => continue,
            };
            turns.push(Turn {
                id: format!("{}\n{}", w.key, cell.value),
                rank,
                text: w.name(look),
                cell,
            });
        }
        for (pr, _) in self.prs.iter().filter(|(_, yours)| *yours) {
            let (cell, whose) = pr_says(pr);
            // How many checks fail may change; that they fail is what counts.
            let reason = cell.value.trim_start_matches(|c: char| !c.is_alphabetic());
            turns.push(Turn {
                id: format!(
                    "{}#{}\n{reason}",
                    pr.repo.as_deref().unwrap_or(""),
                    pr.number
                ),
                rank: match (whose, cell.state) {
                    (Move::Person, Some("warning")) => 1,
                    (Move::Person, _) => 5,
                    _ => 4,
                },
                text: pr_name(pr, look),
                cell,
            });
        }
        turns.sort_by_key(|t| t.rank);
        turns
    }
}

/// The ids of what stands in "Your turn", for whoever keeps the time. They hold paths:
/// they stay on this machine.
pub fn turn_ids(list: &Value) -> Vec<String> {
    let turns = Board::of(list).turns(&Look::default());
    turns.into_iter().map(|t| t.id).collect()
}

/// `#41 cart`, or only the number with `short`.
fn pr_name(pr: &Pr, look: &Look) -> String {
    match (look.short, pr.branch.as_deref()) {
        (true, _) | (_, None) => format!("#{}", pr.number),
        (false, Some(branch)) => format!("#{} {}", pr.number, leaf(branch)),
    }
}

/// What waits for the user, why, and since when.
fn turn(board: &Board, times: &Times, look: &Look) -> Tile {
    let turns = board.turns(look);
    let n = turns.len();
    let waiting = turns.iter().filter(|t| t.rank == 0).count();
    let mut lines: Vec<Line> = turns
        .into_iter()
        .map(|t| {
            let mut line = Line::text(t.text);
            line.cells.push(t.cell);
            if let Some(since) = times.get(&t.id) {
                line.cells.push(Cell::new(None, since));
            }
            line
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::text("nothing waits for you"));
    }
    let summary = match (n, waiting) {
        (0, _) => "nothing waits for you".to_string(),
        (n, 0) => format!("{n} for you"),
        (n, w) => format!("{n} for you \u{b7} {w} waiting"),
    };
    list_tile("turn", format!("Your turn: {n}"), lines, summary, look)
}

/// The worktrees where an agent works, those that may hang first, with their pull
/// request's number. The rest is only counted.
fn working(board: &Board, look: &Look) -> Tile {
    let mut lines: Vec<(bool, Line)> = Vec::new();
    for w in board.all.iter().filter(|w| w.state() == State::Working) {
        let quiet = w.in_state(State::Working).all(|t| t.quiet);
        let mut line = Line::text(w.name(look));
        line.cells.push(match quiet {
            true => Cell::new(Some("warning"), "quiet"),
            false => Cell::new(Some("busy"), ""),
        });
        if let Some(pr) = &w.pr {
            line.cells.push(Cell::new(None, format!("#{}", pr.number)));
        }
        lines.push((!quiet, line));
    }
    lines.sort_by_key(|(at_work, _)| *at_work);
    let n = lines.len();
    let idle = board
        .all
        .iter()
        .filter(|w| w.state() == State::Idle)
        .count();
    let mut lines: Vec<Line> = lines.into_iter().map(|(_, line)| line).collect();
    if lines.is_empty() {
        lines.push(Line::text("no agent works"));
    }
    let count = format!("{n} \u{b7} {idle} idle");
    let summary = format!("{n} working \u{b7} {idle} idle");
    list_tile("working", format!("Working: {count}"), lines, summary, look)
}

/// What the tiles say when remora is too old to tell of pull requests: not that there are none.
const UNTOLD: &str = "this remora does not tell";

/// The open pull requests that are not in "Your turn"; one that stands on another of them
/// is indented under it.
fn prs(board: &Board, look: &Look) -> Tile {
    let open: Vec<&Pr> = board
        .prs
        .iter()
        .filter(|(_, yours)| !yours)
        .map(|(pr, _)| pr)
        .collect();
    // What a pull request stands on: the one whose branch is its base, in its repository.
    let under = |pr: &Pr| {
        open.iter().position(|p| {
            p.number != pr.number && p.repo == pr.repo && p.branch.is_some() && p.branch == pr.base
        })
    };
    let rank = |pr: &Pr| pr_says(pr).0.rank();
    // A stack is as urgent as its most urgent part.
    fn worst(
        at: usize,
        open: &[&Pr],
        under: &dyn Fn(&Pr) -> Option<usize>,
        rank: &dyn Fn(&Pr) -> u8,
        seen: &mut Vec<usize>,
    ) -> u8 {
        if seen.contains(&at) {
            return 4;
        }
        seen.push(at);
        let below = (0..open.len())
            .filter(|i| under(open[*i]) == Some(at))
            .map(|i| worst(i, open, under, rank, seen))
            .min()
            .unwrap_or(4);
        rank(open[at]).min(below)
    }
    let line = |pr: &Pr, indent: u8| {
        let cell = pr_says(pr).0;
        Line {
            text: pr_name(pr, look),
            cells: match cell == Cell::default() {
                true => Vec::new(),
                false => vec![cell],
            },
            indent,
        }
    };
    let mut roots: Vec<usize> = (0..open.len())
        .filter(|i| under(open[*i]).is_none())
        .collect();
    roots.sort_by_key(|i| worst(*i, &open, &under, &rank, &mut Vec::new()));
    let mut lines = Vec::new();
    let mut done: Vec<usize> = Vec::new();
    let mut todo: Vec<(usize, u8)> = roots.into_iter().rev().map(|i| (i, 0)).collect();
    while let Some((at, depth)) = todo.pop() {
        if done.contains(&at) {
            continue;
        }
        done.push(at);
        lines.push(line(open[at], depth.min(2)));
        let on_it = (0..open.len()).filter(|i| under(open[*i]) == Some(at));
        todo.extend(on_it.rev().map(|i| (i, depth.saturating_add(1))));
    }
    // Two that name each other as base are no stack; they still get their lines.
    for (at, pr) in open.iter().enumerate() {
        if !done.contains(&at) {
            lines.push(line(pr, 0));
        }
    }
    let (label, said) = match (open.len(), board.told) {
        (0, false) => ("Other pull requests".to_string(), UNTOLD.to_string()),
        (0, true) => ("Other pull requests: 0".into(), "no others known".into()),
        (n, _) => (
            format!("Other pull requests: {n}"),
            format!("{n} others open"),
        ),
    };
    if lines.is_empty() {
        lines.push(Line::text(said.clone()));
    }
    list_tile("prs", label, lines, said, look)
}

/// The three tiles for what `remora ctl list --json` said.
pub fn tiles(list: &Value, times: &Times, look: &Look) -> Vec<Tile> {
    let board = Board::of(list);
    let mut look = look.clone();
    if look.plain {
        look.lines = look.lines.min(PLAIN_LINES);
    }
    vec![
        turn(&board, times, &look),
        working(&board, &look),
        prs(&board, &look),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal of a worktree, with what else the list says of it. All names are made up.
    fn s(id: u64, state: &str, name: &str, branch: &str, more: Value) -> Value {
        let mut v = json!({
            "id": id, "state": state, "title": "SECRET TITLE", "note": "SECRET NOTE",
            "group": {"key": format!("/src/{name}"), "name": name, "branch": branch,
                      "depth": 0, "parent": null, "repo": "shop"},
            "pr": null,
        });
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    }

    fn pr(number: u64, more: Value) -> Value {
        let mut v = json!({"number": number, "state": "open", "checks": "none",
                           "counts": {"passed": 0, "failed": 0, "pending": 0},
                           "review": "none", "auto_merge": false, "repo": "owner/shop"});
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    }

    fn failing(number: u64, failed: u64) -> Value {
        pr(
            number,
            json!({"checks": "failing", "counts": {"passed": 4, "failed": failed, "pending": 1}}),
        )
    }

    fn board() -> Value {
        json!({"sessions": [
            s(1, "idle", "shop", "main", json!({})),
            s(2, "working", "shop-cart", "feat/cart", json!({"pr": pr(41, json!({
                "checks": "pending", "counts": {"passed": 3, "failed": 0, "pending": 2}}))})),
            s(3, "working", "shop-coupons", "feat/coupons", json!({})),
            s(4, "needs-you", "shop-coupons", "feat/coupons", json!({"note": "plan"})),
            s(5, "unseen", "docs-site", "fix/typo", json!({})),
            s(6, "idle", "shop-search", "feat/search", json!({"pr": failing(43, 2)})),
            s(7, "dormant", "docs-old", "old", json!({"pr": pr(5, json!({"state": "merged"}))})),
        ]})
    }

    fn make(list: &Value) -> Vec<Tile> {
        tiles(list, &Times::new(), &Look::default())
    }

    fn of<'a>(tiles: &'a [Tile], key: &str) -> &'a Value {
        &tiles.iter().find(|t| t.key == key).unwrap().body
    }

    fn texts(tile: &Value) -> Vec<String> {
        tile["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| match l.as_str() {
                Some(plain) => plain.to_string(),
                None => l["text"].as_str().unwrap().to_string(),
            })
            .collect()
    }

    /// The text of each line with its first cell.
    fn said(tile: &Value) -> Vec<(String, String, String)> {
        let cell = |l: &Value, key: &str| l["cells"][0][key].as_str().unwrap_or("").to_string();
        let lines = tile["lines"].as_array().unwrap().iter();
        lines
            .map(|l| {
                let text = l["text"].as_str().unwrap().to_string();
                (text, cell(l, "state"), cell(l, "value"))
            })
            .collect()
    }

    fn line(text: &str, state: &str, value: &str) -> (String, String, String) {
        (text.into(), state.into(), value.into())
    }

    #[test]
    fn your_turn_says_who_waits_why_and_only_since_when_it_is_known() {
        let list = board();
        let ids = turn_ids(&list);
        assert_eq!(ids.len(), 3);
        let times = Times::from([(ids[0].clone(), "17:41".to_string())]);
        let tiles = tiles(&list, &times, &Look::default());
        let turn = of(&tiles, "remora.turn");
        assert_eq!(turn["label"], "Your turn: 3");
        assert_eq!(turn["valid_minutes"], 15);
        assert_eq!(turn["summary"], "3 for you \u{b7} 1 waiting");
        // The agent that waits, what is done and unseen, the pull request nobody works on.
        assert_eq!(
            said(turn),
            [
                line("shop-coupons", "problem", "plan"),
                line("docs-site", "warning", "done"),
                line("#43 search", "warning", "2 fail"),
            ]
        );
        assert_eq!(turn["lines"][0]["cells"][1], json!({"value": "17:41"}));
        assert_eq!(turn["lines"][1]["cells"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_reason_is_one_of_a_few_words_and_never_the_note() {
        for (note, word) in [
            ("question", "question"),
            ("plan", "plan"),
            ("permission: Bash", "allow?"),
            ("permission", "allow?"),
            ("input", "input"),
            ("stopped with an error", "error"),
            ("interrupted", "cut off"),
            ("SECRET plan", "waits"),
            ("", "waits"),
        ] {
            let list =
                json!({"sessions": [s(1, "needs-you", "shop", "main", json!({"note": note}))]});
            assert_eq!(
                said(of(&make(&list), "remora.turn")),
                [line("shop", "problem", word)],
                "{note}"
            );
            assert!(word.chars().count() <= 8);
        }
    }

    #[test]
    fn done_with_work_behind_it_says_so_and_still_stands_there() {
        let list = json!({"sessions": [
            s(1, "unseen", "server", "a", json!({"background": true})),
            s(2, "unseen", "plain", "b", json!({"background": false})),
            // One of two is done for good.
            s(3, "unseen", "both", "c", json!({"background": true})),
            s(4, "unseen", "both", "c", json!({})),
        ]});
        assert_eq!(
            said(of(&make(&list), "remora.turn")),
            [
                line("plain", "warning", "done"),
                line("both", "warning", "done"),
                line("server", "warning", "done +bg"),
            ]
        );
    }

    #[test]
    fn a_pull_request_is_yours_only_when_no_agent_is_on_it() {
        let turn = |state: &str, pr: Value| {
            let list = json!({"sessions": [s(1, state, "w", "feat/w", json!({"pr": pr}))]});
            let tiles = make(&list);
            let mine = said(of(&tiles, "remora.turn"));
            let others = of(&tiles, "remora.prs")["label"]
                .as_str()
                .unwrap()
                .to_string();
            // Each open pull request stands in exactly one of the two lists.
            let here = mine.iter().any(|(text, _, _)| text == "#9 w");
            assert_eq!(
                others,
                format!("Other pull requests: {}", usize::from(!here))
            );
            mine.into_iter().find(|_| here).map(|(_, _, word)| word)
        };
        let yours = |word: &str| Some(word.to_string());
        assert_eq!(turn("idle", failing(9, 1)), yours("1 fail"));
        assert_eq!(turn("ended", failing(9, 0)), yours("failing"));
        for busy in ["working", "needs-you", "unseen"] {
            assert_eq!(turn(busy, failing(9, 1)), None, "{busy}");
        }
        let green = |more: Value| {
            let mut v = pr(9, json!({"checks": "passing"}));
            v.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            v
        };
        assert_eq!(
            turn("idle", green(json!({"conflict": true}))),
            yours("conflict")
        );
        assert_eq!(
            turn("idle", green(json!({"review": "changes"}))),
            yours("changes")
        );
        assert_eq!(
            turn("idle", green(json!({"review": "approved"}))),
            yours("merge")
        );
        assert_eq!(turn("idle", green(json!({"ready": true}))), yours("merge"));
        // Green alone is not reviewed, and what merges by itself needs nobody.
        assert_eq!(turn("idle", green(json!({}))), None);
        assert_eq!(
            turn("idle", green(json!({"ready": true, "auto_merge": true}))),
            None
        );
        let approved = pr(9, json!({"checks": "pending", "review": "approved"}));
        assert_eq!(turn("idle", approved), None);
        // A draft's red checks are no news; a question to a person always is one.
        let mut draft = failing(9, 1);
        draft["state"] = json!("draft");
        assert_eq!(turn("idle", draft.clone()), None);
        draft["turn"] = json!("asks");
        assert_eq!(turn("working", draft), yours("asks you"));
    }

    #[test]
    fn a_question_to_a_person_is_the_reason_given_whatever_else_holds() {
        for state in ["idle", "working"] {
            for more in [
                json!({"conflict": true}),
                json!({"review": "changes"}),
                json!({"state": "draft"}),
                json!({"state": "draft", "conflict": true, "review": "changes"}),
            ] {
                let mut asks = failing(9, 1);
                asks["turn"] = json!("asks");
                asks.as_object_mut()
                    .unwrap()
                    .extend(more.as_object().unwrap().clone());
                let list = json!({"sessions": [
                    s(1, "unseen", "done", "feat/done", json!({})),
                    s(2, state, "w", "feat/w", json!({"pr": asks})),
                    s(3, "needs-you", "waits", "feat/waits", json!({"note": "plan"})),
                ]});
                let tiles = make(&list);
                // Right after the red lines, and nowhere else.
                assert_eq!(
                    said(of(&tiles, "remora.turn")),
                    [
                        line("waits", "problem", "plan"),
                        line("#9 w", "warning", "asks you"),
                        line("done", "warning", "done"),
                    ],
                    "{state} {more}"
                );
                assert_eq!(texts(of(&tiles, "remora.prs")), ["no others known"]);
            }
        }
    }

    #[test]
    fn a_pull_request_in_two_worktrees_counts_once_and_as_worked_on() {
        let list = json!({"sessions": [
            s(1, "idle", "one", "feat/w", json!({"pr": failing(9, 1)})),
            s(2, "working", "two", "feat/w", json!({"pr": failing(9, 1)})),
        ]});
        let tiles = make(&list);
        assert_eq!(texts(of(&tiles, "remora.turn")), ["nothing waits for you"]);
        assert_eq!(texts(of(&tiles, "remora.prs")), ["#9 w"]);
    }

    #[test]
    fn working_names_the_pull_request_and_who_may_hang() {
        let list = json!({"sessions": [
            s(1, "working", "cart", "feat/cart", json!({"note": "Bash", "pr": failing(41, 1)})),
            s(2, "working", "slow", "b", json!({"note": "Bash \u{b7} quiet 19m"})),
            s(3, "working", "stuck", "c", json!({"note": "Bash \u{b7} quiet 20m"})),
            s(4, "idle", "calm", "d", json!({})),
            s(5, "dormant", "empty", "e", json!({})),
        ]});
        let tiles = make(&list);
        let working = of(&tiles, "remora.working");
        assert_eq!(working["label"], "Working: 3 \u{b7} 2 idle");
        assert_eq!(
            said(working),
            [
                line("stuck", "warning", "quiet"),
                line("cart", "busy", ""),
                line("slow", "busy", ""),
            ]
        );
        assert_eq!(working["lines"][1]["cells"][1], json!({"value": "#41"}));
    }

    #[test]
    fn other_pull_requests_stand_under_the_one_they_are_based_on() {
        let list = json!({"sessions": [
            s(1, "idle", "typo", "fix/typo", json!({"pr": pr(7, json!({"checks": "passing"}))})),
            s(2, "working", "cart", "feat/cart", json!({"pr": pr(41, json!({
                "checks": "pending", "counts": {"passed": 3, "failed": 0, "pending": 2}}))})),
            s(3, "working", "coupons", "feat/coupons", json!({"pr": pr(42, json!({
                "state": "draft", "base": "feat/cart", "checks": "failing",
                "counts": {"passed": 4, "failed": 1, "pending": 0}}))})),
            s(4, "idle", "new", "feat/new", json!({"pr": pr(44, json!({}))})),
        ]});
        let tiles = make(&list);
        let prs = of(&tiles, "remora.prs");
        // The stack with the failing checks comes first.
        assert_eq!(
            said(prs),
            [
                line("#41 cart", "busy", "2 left"),
                line("#42 coupons", "warning", "1 fail"),
                line("#7 typo", "ok", "passed"),
                line("#44 new", "", ""),
            ]
        );
        assert_eq!(prs["lines"][1]["indent"], 1);
        // Nothing to say is no empty column.
        assert_eq!(prs["lines"][3], json!({"text": "#44 new"}));
        assert_eq!(prs["label"], "Other pull requests: 4");
    }

    #[test]
    fn a_rahmen_without_cells_gets_the_same_as_plain_lines() {
        let look = Look {
            plain: true,
            ..Look::default()
        };
        let list = board();
        let times = Times::from([(turn_ids(&list)[0].clone(), "17:41".to_string())]);
        let tiles = tiles(&list, &times, &look);
        assert_eq!(
            texts(of(&tiles, "remora.turn")),
            [
                "shop-coupons: plan, 17:41",
                "docs-site: done",
                "#43 search: 2 fail"
            ]
        );
        assert_eq!(
            texts(of(&tiles, "remora.working")),
            ["shop-cart: working, #41"]
        );
        assert_eq!(texts(of(&tiles, "remora.prs")), ["#41 cart: 2 left"]);
        // Nothing a rahmen before lines with cells would refuse.
        for tile in &tiles {
            assert!(tile.body.get("summary").is_none());
            let lines = tile.body["lines"].as_array().unwrap();
            assert!(lines.iter().all(Value::is_string));
        }
        // Such a rahmen keeps 8 lines: the count of the rest must be among them.
        let long = super::tiles(&many(12), &Times::new(), &look);
        let lines = texts(of(&long, "remora.turn"));
        assert_eq!((lines.len(), lines[7].as_str()), (8, "+ 5 more"));
    }

    fn many(n: u64) -> Value {
        let one = |n: u64| s(n, "unseen", &format!("w{n}"), "b", json!({}));
        json!({ "sessions": (1..=n).map(one).collect::<Vec<_>>() })
    }

    #[test]
    fn nothing_from_a_conversation_leaves_and_names_can_be_shortened() {
        let look = Look {
            short: true,
            ..Look::default()
        };
        let mut list = board();
        list["sessions"][3]["note"] = json!("SECRET NOTE");
        let sent = |look: &Look| {
            let tiles = tiles(&list, &Times::new(), look);
            serde_json::to_string(&tiles.iter().map(|t| &t.body).collect::<Vec<_>>()).unwrap()
        };
        assert!(!sent(&Look::default()).contains("SECRET"));
        assert!(!sent(&Look::default()).contains("/src/"));
        let short = sent(&look);
        for name in ["SECRET", "shop", "cart", "coupons", "docs", "search"] {
            assert!(!short.contains(name), "{name} in {short}");
        }
        let tiles = tiles(&list, &Times::new(), &look);
        assert_eq!(texts(of(&tiles, "remora.turn")), ["sc", "ds", "#43"]);
        assert_eq!(texts(of(&tiles, "remora.working")), ["sc"]);
        assert_eq!(texts(of(&tiles, "remora.prs")), ["#41"]);
        // The time is kept by the same ids, however the names are written.
        assert!(turn_ids(&list)[0].starts_with("/src/shop-coupons"));
    }

    #[test]
    fn a_remora_that_does_not_tell_of_pull_requests_is_not_shown_as_having_none() {
        let old = json!({"sessions": [{"id": 1, "state": "working",
                                       "group": {"key": "/src/shop", "name": "shop"}}]});
        let tiles = make(&old);
        let prs = of(&tiles, "remora.prs");
        assert_eq!(texts(prs), [UNTOLD]);
        assert_eq!(prs["summary"], UNTOLD);
        assert_eq!(prs["label"], "Other pull requests");
    }

    /// The other tests write the list by hand; this one asks remora itself, so a key or a
    /// note that is renamed there fails here.
    #[test]
    fn remoras_own_list_fills_the_tiles() {
        use remora_ui::{hub::Hub, scenario::Scenario, server, session::Clock};
        let hub = Hub::new(Clock::fixed(), || {});
        let script = r#"
session cart
^0 {"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","cwd":"/work/shop"}
branch feat/cart
%0 {"number":41,"state":"open","checks":"pending","counts":{"passed":2,"pending":1},"repo":"owner/shop"}
session coupons
^0 {"hook_event_name":"SessionEnd","cwd":"/work/shop-coupons"}
branch feat/coupons
%0 {"number":42,"state":"open","base":"feat/cart","repo":"owner/shop","conflict":true}
session watch
^0 {"hook_event_name":"Stop","background":1,"cwd":"/work/shop-watch"}
session broken
^0 {"hook_event_name":"StopFailure","cwd":"/work/shop-broken"}
session build
^0 {"hook_event_name":"PreToolUse","tool_name":"Bash","cwd":"/work/shop-build"}
session ask
^0 {"hook_event_name":"PreToolUse","tool_name":"Bash","cwd":"/work/shop-ask"}
^+1 {"hook_event_name":"Notification","notification_type":"permission_prompt","cwd":"/work/shop-ask"}
"#;
        Scenario::parse(script)
            .unwrap()
            .start(&hub)
            .advance(&hub, 5000);
        let web = server::start(hub.clone(), 0).unwrap();
        let ask = || {
            let list = server::ctl_request(web.port, &web.key(), &json!({"cmd": "list"})).unwrap();
            make(&list)
        };
        let tiles = ask();
        assert_eq!(
            said(of(&tiles, "remora.turn")),
            [
                line("shop", "problem", "question"),
                line("shop-broken", "problem", "error"),
                line("shop-ask", "problem", "allow?"),
                line("shop-watch", "warning", "done +bg"),
                line("#42 coupons", "warning", "conflict"),
            ]
        );
        assert_eq!(
            said(of(&tiles, "remora.working")),
            [line("shop-build", "busy", "")]
        );
        assert_eq!(
            said(of(&tiles, "remora.prs")),
            [line("#41 cart", "busy", "1 left")]
        );
        // Nothing came from the build for half an hour: remora's own words for it.
        hub.clock.set(30 * 60 * 1000);
        assert_eq!(
            said(of(&ask(), "remora.working")),
            [line("shop-build", "warning", "quiet")]
        );
    }

    #[test]
    fn the_panel_scenario_shows_every_kind_of_line() {
        use remora_ui::{hub::Hub, scenario::Scenario, server, session::Clock};
        let hub = Hub::new(Clock::fixed(), || {});
        let script = include_str!("../../../scenarios/panel.scn");
        let mut player = Scenario::parse(script).unwrap().start(&hub);
        let web = server::start(hub.clone(), 0).unwrap();
        let mut at = |ms: u64| {
            player.advance(&hub, ms);
            let list = server::ctl_request(web.port, &web.key(), &json!({"cmd": "list"})).unwrap();
            make(&list)
        };
        assert_eq!(of(&at(5000), "remora.turn")["label"], "Your turn: 3");
        let tiles = at(30_000);
        assert_eq!(
            said(of(&tiles, "remora.turn")),
            [
                line("coupons", "problem", "plan"),
                line("typo", "warning", "done"),
                line("watch", "warning", "done +bg"),
                line("#43 search-ranking", "warning", "2 fail"),
                line("#42 invoices", "ok", "merge"),
            ]
        );
        let working = of(&tiles, "remora.working");
        assert_eq!(working["label"], "Working: 2 \u{b7} 3 idle");
        assert_eq!(texts(working), ["cart", "header"]);
        assert_eq!(
            said(of(&tiles, "remora.prs")),
            [
                line("#41 cart", "busy", "7 left"),
                line("#44 cart-badges", "warning", "6 fail"),
            ]
        );
    }

    #[test]
    fn an_empty_board_and_a_long_one_still_give_three_whole_tiles() {
        let empty = make(&json!({"sessions": []}));
        assert_eq!(empty.len(), 3);
        for (key, label, text) in [
            ("remora.turn", "Your turn: 0", "nothing waits for you"),
            (
                "remora.working",
                "Working: 0 \u{b7} 0 idle",
                "no agent works",
            ),
            ("remora.prs", "Other pull requests: 0", "no others known"),
        ] {
            assert_eq!(of(&empty, key)["label"], label);
            assert_eq!(texts(of(&empty, key)), [text]);
        }
        // The label has the whole number, also when the lines run out.
        let long = make(&many(30));
        let lines = texts(of(&long, "remora.turn"));
        assert_eq!((lines.len(), lines[15].as_str()), (16, "+ 15 more"));
        assert_eq!(of(&long, "remora.turn")["label"], "Your turn: 30");
        // As many as fit: no line of the sender's own that the panel would count wrong.
        assert_eq!(texts(of(&make(&many(16)), "remora.turn"))[15], "w16");
    }
}
