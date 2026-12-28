//! From remora's list to rahmen's tiles. Nothing here touches the network or the clock:
//! the same list gives the same tiles, so a tile is only sent again when it changed.
//!
//! What leaves the machine: names of repositories, worktrees and branches, for a terminal
//! outside a repository its folder's name, states, pull request numbers and counts. Never
//! a terminal's title or note, which can carry text from a conversation.

use serde_json::{json, Value};

/// How the tiles are to look and what they may say.
#[derive(Clone, Debug)]
pub struct Look {
    /// Keys are `<prefix>.waits`, `.sessions`, `.prs` and `.watch.1`.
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
    Idle,
    Ended,
    Dormant,
}

impl State {
    fn parse(word: &str) -> State {
        match word {
            "needs-you" => State::NeedsYou,
            "unseen" => State::Unseen,
            "working" => State::Working,
            "idle" => State::Idle,
            "ended" => State::Ended,
            // A worktree without a terminal, and any word a later remora adds.
            _ => State::Dormant,
        }
    }

    /// rahmen's mark for it: only what wants the user's eye gets one.
    fn mark(self) -> Option<&'static str> {
        match self {
            State::NeedsYou => Some("problem"),
            State::Unseen => Some("warning"),
            State::Working => Some("busy"),
            _ => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            State::NeedsYou => "waits",
            State::Unseen => "unseen",
            State::Working => "working",
            State::Idle => "idle",
            State::Ended => "ended",
            State::Dormant => "",
        }
    }
}

/// A pull request as `remora ctl list --json` gives it under `pr`.
#[derive(Clone, Debug)]
struct Pr {
    number: u64,
    repo: Option<String>,
    draft: bool,
    checks: String,
    passed: u64,
    total: u64,
    review: String,
    conflict: bool,
    ready: bool,
    base: Option<String>,
    turn: Option<String>,
    comments: Option<u64>,
    /// The branch it is of: the worktree's.
    branch: Option<String>,
}

/// A worktree on remora's board with its terminals.
#[derive(Clone, Debug)]
struct Worktree {
    key: String,
    name: String,
    branch: Option<String>,
    repo: Option<String>,
    /// Number and state of each terminal; a worktree without one has none.
    terminals: Vec<(u64, State)>,
    /// Open or draft only.
    pr: Option<Pr>,
}

impl Worktree {
    fn state(&self) -> State {
        self.terminals
            .iter()
            .map(|(_, s)| *s)
            .min()
            .unwrap_or(State::Dormant)
    }
}

fn worktrees(list: &Value) -> Vec<Worktree> {
    let mut all: Vec<Worktree> = Vec::new();
    for s in list["sessions"].as_array().into_iter().flatten() {
        let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(str::to_string);
        let group = &s["group"];
        let key = group["key"].as_str().unwrap_or("").to_string();
        let state = State::parse(s["state"].as_str().unwrap_or(""));
        let branch = text(&group["branch"]);
        let at = match all.iter().position(|w| w.key == key) {
            Some(at) => at,
            None => {
                all.push(Worktree {
                    key: key.clone(),
                    name: text(&group["name"]).unwrap_or_else(|| "elsewhere".into()),
                    branch: branch.clone(),
                    repo: text(&group["repo"]),
                    terminals: Vec::new(),
                    pr: None,
                });
                all.len() - 1
            }
        };
        if state != State::Dormant {
            all[at]
                .terminals
                .push((s["id"].as_u64().unwrap_or(0), state));
        }
        let pr = &s["pr"];
        let open = matches!(pr["state"].as_str(), Some("open" | "draft"));
        if let Some(number) = pr["number"].as_u64().filter(|_| open) {
            let count = |key: &str| pr["counts"][key].as_u64().unwrap_or(0);
            all[at].pr = Some(Pr {
                number,
                repo: text(&pr["repo"]),
                draft: pr["state"] == "draft",
                checks: pr["checks"].as_str().unwrap_or("none").to_string(),
                passed: count("passed"),
                total: count("passed") + count("failed") + count("pending"),
                review: pr["review"].as_str().unwrap_or("none").to_string(),
                conflict: pr["conflict"].as_bool().unwrap_or(false),
                ready: pr["ready"].as_bool().unwrap_or(false),
                base: text(&pr["base"]),
                turn: text(&pr["turn"]),
                comments: pr["comments"].as_u64(),
                branch,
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

    /// Most urgent first, like `State`.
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
    head: bool,
}

impl Line {
    fn text(text: impl Into<String>) -> Line {
        Line {
            text: text.into(),
            ..Line::default()
        }
    }

    fn head(text: impl Into<String>) -> Line {
        Line {
            text: text.into(),
            head: true,
            ..Line::default()
        }
    }

    fn to_json(&self, plain: bool) -> Value {
        // rahmen takes 160 characters a line; a name is far from that.
        let cut = |t: &str| t.chars().take(160).collect::<String>();
        if plain {
            let said: Vec<&str> = self
                .cells
                .iter()
                .map(|c| c.value.as_str())
                .filter(|v| !v.is_empty() && *v != "-")
                .collect();
            // rahmen takes spaces off the start of a line, so an indent has to be a sign.
            let lead = match self.indent {
                0 => String::new(),
                n => format!("{} ", "-".repeat(n as usize)),
            };
            return json!(cut(&match (self.head, said.is_empty()) {
                (true, _) => format!("{}:", self.text),
                (false, true) => format!("{lead}{}", self.text),
                (false, false) => format!("{lead}{}: {}", self.text, said.join(", ")),
            }));
        }
        let mut v = json!({ "text": cut(&self.text) });
        if self.head {
            v["head"] = json!(true);
            return v;
        }
        if !self.cells.is_empty() {
            v["cells"] = self.cells.iter().take(3).map(Cell::to_json).collect();
        }
        if self.indent > 0 {
            v["indent"] = json!(self.indent.min(2));
        }
        v
    }
}

fn list_tile(key: String, label: &str, lines: &[Line], summary: String, look: &Look) -> Tile {
    let mut body = json!({
        "kind": "list", "label": label,
        "lines": lines.iter().map(|l| l.to_json(look.plain)).collect::<Vec<_>>(),
        "valid_minutes": look.valid_minutes,
    });
    if !look.plain {
        body["summary"] = json!(summary.chars().take(60).collect::<String>());
    }
    Tile { key, body }
}

/// Keeps a list within `max` lines; what is left out is said in the last one.
fn fit(mut lines: Vec<Line>, max: usize) -> Vec<Line> {
    let max = max.max(2);
    if lines.len() > max {
        let left = lines.iter().skip(max - 1).filter(|l| !l.head).count();
        lines.truncate(max - 1);
        // A heading is never the last thing before the count.
        while lines.last().is_some_and(|l| l.head) {
            lines.pop();
        }
        lines.push(Line::text(format!("+ {left} more")));
    }
    lines
}

/// How many terminals wait for the user.
fn waits(all: &[Worktree], look: &Look) -> Tile {
    let n = all
        .iter()
        .flat_map(|w| &w.terminals)
        .filter(|(_, s)| *s == State::NeedsYou)
        .count();
    let mut body = json!({
        "kind": "number", "label": "Waiting for you", "value": n,
        "valid_minutes": look.valid_minutes,
    });
    // Every rahmen takes a state here, and one that knows it keeps the last: always said.
    body["state"] = json!(if n > 0 { "problem" } else { "ok" });
    if !look.plain {
        body["summary"] = json!(match n {
            0 => "nobody waits".to_string(),
            n => format!("{n} waiting"),
        });
    }
    Tile {
        key: format!("{}.waits", look.prefix),
        body,
    }
}

/// One line per worktree, the ones that want the user first. Under a heading per
/// repository when there is more than one. When the lines run out the quietest
/// worktrees are left out first, whichever repository they are of.
fn sessions(all: &[Worktree], look: &Look) -> Tile {
    let name = |w: &Worktree| match look.short {
        true => initials(&w.name),
        false => w.name.clone(),
    };
    let mut ranked: Vec<&Worktree> = all.iter().collect();
    ranked.sort_by_key(|w| w.state());
    let repo = |w: &Worktree| w.repo.clone().unwrap_or_else(|| "elsewhere".into());
    // How many lines `shown` worktrees take, with headings and the line for the rest.
    let needs = |shown: &[&Worktree]| {
        let mut repos: Vec<String> = shown.iter().map(|w| repo(w)).collect();
        repos.sort();
        repos.dedup();
        let heads = if repos.len() > 1 { repos.len() } else { 0 };
        shown.len() + heads + usize::from(shown.len() < ranked.len())
    };
    let mut shown: Vec<&Worktree> = Vec::new();
    for w in &ranked {
        shown.push(w);
        if needs(&shown) > look.lines.max(2) {
            shown.pop();
            break;
        }
    }
    let mut repos: Vec<String> = Vec::new();
    for w in &shown {
        if !repos.contains(&repo(w)) {
            repos.push(repo(w));
        }
    }
    let mut lines = Vec::new();
    for r in &repos {
        if repos.len() > 1 {
            lines.push(Line::head(match look.short {
                true => initials(r),
                false => r.clone(),
            }));
        }
        for w in shown.iter().filter(|w| &repo(w) == r) {
            let state = w.state();
            let many = match w.terminals.len() {
                0 | 1 => String::new(),
                n => format!("x{n}"),
            };
            let mut line = Line::text(name(w));
            if state.mark().is_some() || !many.is_empty() {
                let said = match (look.plain, many.is_empty()) {
                    (true, true) => state.word().to_string(),
                    (true, false) => format!("{} {many}", state.word()),
                    (false, _) => many,
                };
                line.cells.push(Cell::new(state.mark(), said.trim()));
            }
            lines.push(line);
        }
    }
    if shown.len() < ranked.len() {
        lines.push(Line::text(format!("+ {} more", ranked.len() - shown.len())));
    }
    if lines.is_empty() {
        lines.push(Line::text("no worktrees on the board"));
    }
    let count = |s: State| all.iter().filter(|w| w.state() == s).count();
    let summary = format!(
        "{} waiting \u{b7} {} unseen \u{b7} {} working",
        count(State::NeedsYou),
        count(State::Unseen),
        count(State::Working)
    );
    list_tile(
        format!("{}.sessions", look.prefix),
        "Sessions",
        &lines,
        summary,
        look,
    )
}

/// The cells of a pull request, most important first: checks, review, comments. Plain
/// lines have no marks, so there a word says what the mark would.
fn pr_cells(pr: &Pr, plain: bool) -> Vec<Cell> {
    let counted = match pr.total {
        0 => "-".to_string(),
        total => format!("{}/{total}", pr.passed),
    };
    let counted = |word: &str| match plain {
        true => format!("{counted} {word}"),
        false => counted.clone(),
    };
    let checks = match (pr.conflict, pr.checks.as_str()) {
        (true, _) => Cell::new(Some("problem"), "conflict"),
        (_, "failing") => Cell::new(Some("problem"), counted("failing")),
        (_, "pending") => Cell::new(Some("busy"), counted("running")),
        (_, "passing") => Cell::new(Some("ok"), counted("passed")),
        _ => Cell::new(None, "-"),
    };
    let review = match (pr.turn.as_deref(), pr.review.as_str()) {
        (Some("asks"), _) => Cell::new(Some("warning"), "asks you"),
        (_, "changes") => Cell::new(Some("warning"), "changes"),
        (_, "approved") => Cell::new(Some("ok"), "approved"),
        _ if pr.ready => Cell::new(Some("ok"), "reviewed"),
        (Some("points"), _) => Cell::new(Some("busy"), "points"),
        (Some("waiting"), _) => Cell::new(None, "review"),
        _ if pr.draft => Cell::new(None, "draft"),
        _ => Cell::new(None, "-"),
    };
    let mut cells = vec![checks, review];
    if let Some(n) = pr.comments {
        cells.push(Cell::new(None, format!("{n} cmt")));
    }
    // A cell that says nothing only keeps its column; at the end of a line it is noise.
    while cells
        .last()
        .is_some_and(|c| c.state.is_none() && c.value == "-")
    {
        cells.pop();
    }
    cells
}

/// What the tiles say when remora is too old to tell of pull requests: not that there are none.
const UNTOLD: &str = "this remora does not tell";

/// One line per open pull request; one that stands on another is indented under it.
/// `told`: remora says of every terminal whether it knows a pull request.
fn prs(all: &[Worktree], told: bool, look: &Look) -> Tile {
    // The same pull request can show in several worktrees' terminals: once is enough.
    let mut open: Vec<&Pr> = Vec::new();
    for pr in all.iter().filter_map(|w| w.pr.as_ref()) {
        if !open
            .iter()
            .any(|p| p.number == pr.number && p.repo == pr.repo)
        {
            open.push(pr);
        }
    }
    // What a pull request stands on: the one whose branch is its base, in its repository.
    let under = |pr: &Pr| {
        open.iter().position(|p| {
            p.number != pr.number && p.repo == pr.repo && p.branch.is_some() && p.branch == pr.base
        })
    };
    let rank = |pr: &Pr| {
        pr_cells(pr, look.plain)
            .iter()
            .map(Cell::rank)
            .min()
            .unwrap_or(4)
    };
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
        let pr = open[at];
        let branch = match (look.short, pr.branch.as_deref()) {
            (true, _) | (_, None) => String::new(),
            (false, Some(b)) => format!(" {}", leaf(b)),
        };
        lines.push(Line {
            text: format!("#{}{branch}", pr.number),
            cells: pr_cells(pr, look.plain),
            indent: depth.min(2),
            head: false,
        });
        let on_it = (0..open.len()).filter(|i| under(open[*i]) == Some(at));
        todo.extend(on_it.rev().map(|i| (i, depth.saturating_add(1))));
    }
    // Two that name each other as base are no stack; they still get their lines.
    for (at, pr) in open.iter().enumerate() {
        if !done.contains(&at) {
            lines.push(Line {
                text: format!("#{}", pr.number),
                cells: pr_cells(pr, look.plain),
                ..Line::default()
            });
        }
    }
    let failing = open.iter().filter(|p| rank(p) == 0).count();
    let summary = match (open.len(), failing) {
        (0, _) if !told => UNTOLD.to_string(),
        (0, _) => "none known".to_string(),
        (n, 0) => format!("{n} open"),
        (n, f) => format!("{n} open \u{b7} {f} with a problem"),
    };
    if lines.is_empty() {
        lines.push(Line::text(match told {
            true => "no open pull requests known",
            false => UNTOLD,
        }));
    }
    list_tile(
        format!("{}.prs", look.prefix),
        "Pull requests",
        &fit(lines, look.lines),
        summary,
        look,
    )
}

/// Whether two worktree folders are the same, however the system spells them.
pub fn same_folder(a: &str, b: &str) -> bool {
    let plain = |p: &str| {
        let p = p.replace('\\', "/");
        let p = p.trim_end_matches('/').to_string();
        // Windows folders differ in case at will; elsewhere case counts.
        match p.as_bytes().get(1) == Some(&b':') {
            true => p.to_lowercase(),
            false => p,
        }
    };
    plain(a) == plain(b)
}

/// The pinned worktree in more detail: its terminals, its pull request line by line.
/// The tile is always filled, also with nothing pinned, so that a sender that stopped
/// shows as an old tile here too.
fn watch(all: &[Worktree], told: bool, pinned: Option<&str>, look: &Look) -> Tile {
    let key = format!("{}.watch.1", look.prefix);
    let Some(pinned) = pinned else {
        let lines = [Line::text("nothing pinned")];
        return list_tile(key, "In view", &lines, "nothing pinned".into(), look);
    };
    let Some(w) = all.iter().find(|w| same_folder(&w.key, pinned)) else {
        let name = pinned.rsplit(['/', '\\']).next().unwrap_or(pinned);
        let name = match look.short {
            true => initials(name),
            false => name.to_string(),
        };
        let lines = [Line::head(name.clone()), Line::text("not on the board")];
        return list_tile(
            key,
            "In view",
            &lines,
            format!("{name}: not on the board"),
            look,
        );
    };
    let name = match (look.short, &w.branch) {
        (true, _) => initials(&w.name),
        (false, Some(branch)) if leaf(branch) != w.name => format!("{} ({})", w.name, leaf(branch)),
        (false, _) => w.name.clone(),
    };
    let mut lines = vec![Line::head(name.clone())];
    for (id, state) in &w.terminals {
        let mut line = Line::text(format!("terminal {id}"));
        line.cells.push(Cell::new(state.mark(), state.word()));
        lines.push(line);
    }
    if w.terminals.is_empty() {
        lines.push(Line::text("no terminal"));
    }
    match &w.pr {
        None if !told => lines.push(Line::text(format!("pull request: {UNTOLD}"))),
        None => lines.push(Line::text("no open pull request known")),
        Some(pr) => {
            let on = all.iter().filter_map(|o| o.pr.as_ref()).find(|p| {
                p.number != pr.number
                    && p.repo == pr.repo
                    && p.branch.is_some()
                    && p.branch == pr.base
            });
            lines.push(Line::text(match (on, pr.draft) {
                (Some(on), _) => format!("#{} on #{}", pr.number, on.number),
                (None, true) => format!("#{} draft", pr.number),
                (None, false) => format!("#{}", pr.number),
            }));
            let cells = pr_cells(pr, look.plain);
            for (what, cell) in ["checks", "review", "comments"].iter().zip(cells) {
                let mut line = Line::text(*what);
                line.indent = 1;
                line.cells.push(match *what {
                    // Here the line says what the number counts.
                    "comments" => Cell::new(None, cell.value.trim_end_matches(" cmt")),
                    _ => cell,
                });
                lines.push(line);
            }
        }
    }
    let summary = match w.state().word() {
        "" => name,
        word => format!("{name}: {word}"),
    };
    list_tile(key, "In view", &fit(lines, look.lines), summary, look)
}

/// The four tiles for what `remora ctl list --json` said. `pinned` is the folder of the
/// worktree to show in detail.
pub fn tiles(list: &Value, pinned: Option<&str>, look: &Look) -> Vec<Tile> {
    let all = worktrees(list);
    // A remora from before `pr` leaves the key out; one that knows of none says null.
    let told = list["sessions"]
        .as_array()
        .is_some_and(|all| all.iter().all(|s| s.get("pr").is_some()));
    let mut look = look.clone();
    if look.plain {
        look.lines = look.lines.min(PLAIN_LINES);
    }
    vec![
        waits(&all, &look),
        sessions(&all, &look),
        prs(&all, told, &look),
        watch(&all, told, pinned, &look),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A board with two repositories. All names are made up.
    fn board() -> Value {
        let s = |id: u64, state: &str, name: &str, branch: &str, repo: &str, pr: Value| {
            json!({
                "id": id, "state": state, "title": "SECRET TITLE", "note": "SECRET NOTE",
                "group": {"key": format!("/src/{name}"), "name": name, "branch": branch,
                          "depth": 0, "parent": null, "repo": repo},
                "pr": pr,
            })
        };
        let pr = |number: u64, more: Value| {
            let mut v = json!({"number": number, "state": "open", "checks": "none",
                               "counts": {"passed": 0, "failed": 0, "pending": 0},
                               "review": "none", "conflict": false, "ready": false,
                               "auto_merge": false, "repo": "owner/shop"});
            v.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            v
        };
        json!({"sessions": [
            s(1, "idle", "shop", "main", "shop", Value::Null),
            s(2, "working", "shop-cart", "feat/cart", "shop",
              pr(41, json!({"checks": "pending", "counts": {"passed": 3, "failed": 0, "pending": 2}}))),
            s(3, "needs-you", "shop-coupons", "feat/coupons", "shop",
              pr(42, json!({"state": "draft", "base": "feat/cart", "checks": "failing",
                            "counts": {"passed": 4, "failed": 1, "pending": 0}}))),
            s(4, "working", "shop-coupons", "feat/coupons", "shop", Value::Null),
            s(5, "unseen", "docs-site", "fix/typo", "docs",
              pr(7, json!({"repo": "owner/docs", "checks": "passing", "review": "approved",
                           "counts": {"passed": 2, "failed": 0, "pending": 0}, "comments": 3}))),
            s(6, "dormant", "docs-old", "old", "docs",
              pr(5, json!({"repo": "owner/docs", "state": "merged"}))),
        ]})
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

    #[test]
    fn the_number_says_how_many_wait_and_turns_into_a_problem() {
        let tiles = tiles(&board(), None, &Look::default());
        let waits = of(&tiles, "remora.waits");
        assert_eq!(waits["kind"], "number");
        assert_eq!(waits["value"], 1);
        assert_eq!(waits["state"], "problem");
        assert_eq!(waits["valid_minutes"], 15);
        let calm = json!({"sessions": [{"id": 1, "state": "working",
                                         "group": {"key": "/src/a", "name": "a"}}]});
        let tiles = super::tiles(&calm, None, &Look::default());
        assert_eq!(of(&tiles, "remora.waits")["value"], 0);
        assert_eq!(of(&tiles, "remora.waits")["state"], "ok");
    }

    #[test]
    fn sessions_stand_under_their_repository_the_waiting_ones_first() {
        let tiles = tiles(&board(), None, &Look::default());
        let sessions = of(&tiles, "remora.sessions");
        // The repository of the worktree that waits comes first, and in it that worktree.
        assert_eq!(
            texts(sessions),
            [
                "shop",
                "shop-coupons",
                "shop-cart",
                "shop",
                "docs",
                "docs-site",
                "docs-old"
            ]
        );
        let lines = sessions["lines"].as_array().unwrap();
        assert_eq!(lines[0], json!({"text": "shop", "head": true}));
        // The most urgent of a worktree's terminals speaks for it; two terminals are said.
        assert_eq!(
            lines[1],
            json!({"text": "shop-coupons", "cells": [{"state": "problem", "value": "x2"}]})
        );
        assert_eq!(lines[2]["cells"], json!([{"state": "busy"}]));
        // A quiet worktree has no mark at all.
        assert_eq!(lines[3], json!({"text": "shop"}));
        assert_eq!(lines[5]["cells"], json!([{"state": "warning"}]));
        assert_eq!(
            sessions["summary"],
            "1 waiting \u{b7} 1 unseen \u{b7} 1 working"
        );
    }

    #[test]
    fn when_lines_run_out_the_quiet_worktrees_go_first_in_every_repository() {
        let look = Look {
            lines: 6,
            ..Look::default()
        };
        let tiles = tiles(&board(), None, &look);
        // Six lines: two headings, three worktrees and the count of the rest. The idle
        // `shop` and the empty `docs-old` are left out, not the unseen one further down.
        assert_eq!(
            texts(of(&tiles, "remora.sessions")),
            [
                "shop",
                "shop-coupons",
                "shop-cart",
                "docs",
                "docs-site",
                "+ 2 more"
            ]
        );
    }

    #[test]
    fn pull_requests_stand_under_the_one_they_are_based_on() {
        let tiles = tiles(&board(), None, &Look::default());
        let prs = of(&tiles, "remora.prs");
        // The stack with the failing checks comes first; the merged one is not listed.
        assert_eq!(texts(prs), ["#41 cart", "#42 coupons", "#7 typo"]);
        let lines = prs["lines"].as_array().unwrap();
        assert_eq!(
            lines[0]["cells"],
            json!([{"state": "busy", "value": "3/5"}])
        );
        assert_eq!(lines[1]["indent"], 1);
        assert_eq!(
            lines[1]["cells"],
            json!([{"state": "problem", "value": "4/5"}, {"value": "draft"}])
        );
        // Comments only where remora knows their number.
        assert_eq!(
            lines[2]["cells"],
            json!([{"state": "ok", "value": "2/2"}, {"state": "ok", "value": "approved"},
                   {"value": "3 cmt"}])
        );
        assert_eq!(prs["summary"], "3 open \u{b7} 1 with a problem");
        // rahmen's limits: at most three cells, eight characters a value.
        for line in lines {
            let cells = line["cells"].as_array().unwrap();
            assert!(cells.len() <= 3);
            assert!(cells
                .iter()
                .all(|c| c["value"].as_str().unwrap_or("").chars().count() <= 8));
        }
    }

    #[test]
    fn a_conflict_and_a_question_to_a_person_show_before_anything_else() {
        let mut board = board();
        board["sessions"][1]["pr"]["conflict"] = json!(true);
        board["sessions"][4]["pr"]["turn"] = json!("asks");
        let tiles = tiles(&board, None, &Look::default());
        let lines = of(&tiles, "remora.prs")["lines"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(
            lines[0]["cells"][0],
            json!({"state": "problem", "value": "conflict"})
        );
        assert_eq!(
            lines[2]["cells"][1],
            json!({"state": "warning", "value": "asks you"})
        );
    }

    #[test]
    fn the_pinned_worktree_shows_in_detail_and_the_tile_is_never_empty() {
        let look = Look::default();
        let nothing = tiles(&board(), None, &look);
        assert_eq!(texts(of(&nothing, "remora.watch.1")), ["nothing pinned"]);
        assert_eq!(of(&nothing, "remora.watch.1")["valid_minutes"], 15);

        // Pinned by its folder, however the system spells it.
        let pinned = tiles(&board(), Some("/src/shop-coupons/"), &look);
        let watch = of(&pinned, "remora.watch.1");
        assert_eq!(
            texts(watch),
            [
                "shop-coupons (coupons)",
                "terminal 3",
                "terminal 4",
                "#42 on #41",
                "checks",
                "review"
            ]
        );
        let lines = watch["lines"].as_array().unwrap();
        assert_eq!(
            lines[1]["cells"],
            json!([{"state": "problem", "value": "waits"}])
        );
        assert_eq!(
            lines[4]["cells"],
            json!([{"state": "problem", "value": "4/5"}])
        );
        assert_eq!(watch["summary"], "shop-coupons (coupons): waits");

        let gone = tiles(&board(), Some("C:\\src\\gone"), &look);
        assert_eq!(
            texts(of(&gone, "remora.watch.1")),
            ["gone", "not on the board"]
        );
        assert!(same_folder("C:\\Src\\Shop\\", "c:/src/shop"));
        assert!(!same_folder("/src/Shop", "/src/shop"));
    }

    #[test]
    fn a_rahmen_without_cells_gets_the_same_as_plain_lines() {
        let look = Look {
            plain: true,
            ..Look::default()
        };
        let tiles = tiles(&board(), Some("/src/docs-site"), &look);
        assert_eq!(
            texts(of(&tiles, "remora.sessions")),
            [
                "shop:",
                "shop-coupons: waits x2",
                "shop-cart: working",
                "shop",
                "docs:",
                "docs-site: unseen",
                "docs-old"
            ]
        );
        assert_eq!(
            texts(of(&tiles, "remora.prs")),
            [
                "#41 cart: 3/5 running",
                "- #42 coupons: 4/5 failing, draft",
                "#7 typo: 2/2 passed, approved, 3 cmt"
            ]
        );
        // Nothing a rahmen before lines with cells would refuse.
        for tile in &tiles {
            assert!(tile.body.get("summary").is_none());
            if tile.body["kind"] == "list" {
                assert!(tile.body["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(Value::is_string));
            } else {
                // Taken by every rahmen, and kept by a new one until it is said again.
                assert_eq!(tile.body["state"], "problem");
            }
        }
        // Such a rahmen keeps 8 lines: the count of the rest must be among them.
        let many: Vec<Value> = (1..=12)
            .map(|n| {
                json!({"id": n, "state": "idle", "pr": null,
                       "group": {"key": format!("/src/w{n}"), "name": format!("w{n}")}})
            })
            .collect();
        let long = super::tiles(&json!({ "sessions": many }), None, &look);
        let lines = texts(of(&long, "remora.sessions"));
        assert_eq!((lines.len(), lines[7].as_str()), (8, "+ 5 more"));
    }

    #[test]
    fn nothing_from_a_conversation_leaves_and_names_can_be_shortened() {
        let look = Look {
            short: true,
            ..Look::default()
        };
        let all = [
            tiles(&board(), Some("/src/shop-cart"), &Look::default()),
            tiles(&board(), Some("/src/shop-cart"), &look),
        ];
        for tiles in &all {
            let sent =
                serde_json::to_string(&tiles.iter().map(|t| &t.body).collect::<Vec<_>>()).unwrap();
            assert!(!sent.contains("SECRET"), "{sent}");
        }
        let short =
            serde_json::to_string(&all[1].iter().map(|t| &t.body).collect::<Vec<_>>()).unwrap();
        for name in ["shop", "cart", "coupons", "docs", "typo"] {
            assert!(!short.contains(name), "{name} in {short}");
        }
        assert_eq!(
            texts(of(&all[1], "remora.sessions")),
            ["s", "sc", "sc", "s", "d", "ds", "do"]
        );
        assert_eq!(texts(of(&all[1], "remora.prs")), ["#41", "#42", "#7"]);
    }

    #[test]
    fn a_remora_that_does_not_tell_of_pull_requests_is_not_shown_as_having_none() {
        let old = json!({"sessions": [{"id": 1, "state": "working",
                                       "group": {"key": "/src/shop", "name": "shop"}}]});
        let tiles = tiles(&old, Some("/src/shop"), &Look::default());
        let prs = of(&tiles, "remora.prs");
        assert_eq!(texts(prs), [UNTOLD]);
        assert_eq!(prs["summary"], UNTOLD);
        let watch = texts(of(&tiles, "remora.watch.1"));
        assert_eq!(watch[2], format!("pull request: {UNTOLD}"));
    }

    /// The other tests write the list by hand; this one asks remora itself, so a key that
    /// is renamed there fails here.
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
%0 {"number":42,"state":"draft","base":"feat/cart","repo":"owner/shop","conflict":true}
"#;
        Scenario::parse(script)
            .unwrap()
            .start(&hub)
            .advance(&hub, 5000);
        let web = server::start(hub.clone(), 0).unwrap();
        let list = server::ctl_request(web.port, &web.key(), &json!({"cmd": "list"})).unwrap();
        let tiles = tiles(&list, Some("/work/shop-coupons"), &Look::default());
        assert_eq!(of(&tiles, "remora.waits")["value"], 1);
        let sessions = of(&tiles, "remora.sessions");
        assert_eq!(texts(sessions), ["shop", "shop-coupons"], "{list}");
        let prs = of(&tiles, "remora.prs");
        assert_eq!(texts(prs), ["#41 cart", "#42 coupons"], "{list}");
        assert_eq!(
            prs["lines"][0]["cells"],
            json!([{"state": "busy", "value": "2/3"}])
        );
        assert_eq!(prs["lines"][1]["indent"], 1);
        assert_eq!(prs["lines"][1]["cells"][0]["value"], "conflict");
        let watch = texts(of(&tiles, "remora.watch.1"));
        assert!(watch.contains(&"#42 on #41".to_string()), "{watch:?}");
    }

    #[test]
    fn an_empty_board_and_a_long_one_still_give_four_whole_tiles() {
        let empty = tiles(&json!({"sessions": []}), None, &Look::default());
        assert_eq!(empty.len(), 4);
        assert_eq!(
            texts(of(&empty, "remora.sessions")),
            ["no worktrees on the board"]
        );
        assert_eq!(
            texts(of(&empty, "remora.prs")),
            ["no open pull requests known"]
        );

        let many: Vec<Value> = (1..=30)
            .map(|n| {
                json!({"id": n, "state": "idle",
                       "group": {"key": format!("/src/w{n}"), "name": format!("w{n}"),
                                 "branch": format!("b{n}"), "repo": "shop"},
                       "pr": {"number": n, "state": "open", "checks": "none"}})
            })
            .collect();
        let long = tiles(&json!({ "sessions": many }), None, &Look::default());
        for key in ["remora.sessions", "remora.prs"] {
            let lines = texts(of(&long, key));
            assert_eq!(lines.len(), 16, "{key}");
            assert_eq!(lines[15], "+ 15 more", "{key}");
        }
    }
}
