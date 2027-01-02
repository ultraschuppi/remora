//! What the window and the browser view share about sessions: the states, what a tile needs
//! to be drawn, and the commands a user can give. No terminals, no network.

/// What a session is doing. With agent hooks this is what the agent reports; without, it
/// is read off the terminal output and can only tell working from quiet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The agent waits for the user: a permission, a question, a plan to approve.
    NeedsYou,
    /// A turn is running, or output is arriving.
    Working,
    /// It finished a turn (or worked and went quiet), and nobody has looked since.
    Unseen,
    Idle,
    Ended,
    /// A worktree with no terminal in it: a place to start one.
    Dormant,
}

impl State {
    /// The word used outside the app: in the browser link's messages and the command line.
    pub fn name(self) -> &'static str {
        match self {
            State::NeedsYou => "needs-you",
            State::Working => "working",
            State::Unseen => "unseen",
            State::Idle => "idle",
            State::Ended => "ended",
            State::Dormant => "dormant",
        }
    }

    pub fn parse(name: &str) -> Option<State> {
        [
            State::NeedsYou,
            State::Working,
            State::Unseen,
            State::Idle,
            State::Ended,
            State::Dormant,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }
}

/// One session as the overview draws it.
/// The work a tile belongs to. Tiles with the same key stand together under one heading.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    /// The worktree's folder (or, outside a repository, the folder itself).
    pub key: String,
    pub name: String,
    pub branch: Option<String>,
    /// How deep it sits under the worktrees it came from; 0 for one of its own.
    pub depth: u8,
}

/// remora's own load for the small chart at the end of the bottom line (#87): a bar a
/// second, each from 0 to 1 of the chart's height, oldest first; a short label; and
/// whether lag passed the line where it needs saying (`resources::LOUD_PAINT_MS`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meter {
    pub bars: Vec<f32>,
    pub label: String,
    pub loud: bool,
}

impl Meter {
    pub fn to_json(&self) -> serde_json::Value {
        // Two decimals are more than a bar a few pixels high can show.
        let bars: Vec<f64> = self
            .bars
            .iter()
            .map(|b| (*b as f64 * 100.0).round() / 100.0)
            .collect();
        serde_json::json!({ "bars": bars, "label": self.label, "loud": self.loud })
    }

    pub fn from_json(v: &serde_json::Value) -> Option<Meter> {
        let bars = v["bars"].as_array()?;
        Some(Meter {
            bars: bars
                .iter()
                .filter_map(|b| b.as_f64())
                .map(|b| (b as f32).clamp(0.0, 1.0))
                .take(240)
                .collect(),
            label: v["label"].as_str().unwrap_or("").chars().take(60).collect(),
            loud: v["loud"].as_bool().unwrap_or(false),
        })
    }
}

/// A switch's state on one stage, as a mark that differs by shape (#132).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    On,
    Some,
    Off,
    Missing,
    Unknown,
    /// An alert fires: its own shape, never a switch's `on` (#135).
    Firing,
    Quiet,
}

impl Mark {
    pub fn glyph(self) -> char {
        match self {
            Mark::On => '\u{25cf}',
            Mark::Some => '\u{25d0}',
            Mark::Off => '\u{25cb}',
            Mark::Missing => '\u{2013}',
            Mark::Unknown => '?',
            Mark::Firing => '\u{25b2}',
            Mark::Quiet => '\u{25cb}',
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Mark::On => "on",
            Mark::Some => "some",
            Mark::Off => "off",
            Mark::Missing => "missing",
            Mark::Unknown => "unknown",
            Mark::Firing => "firing",
            Mark::Quiet => "quiet",
        }
    }

    pub fn parse(word: &str) -> Mark {
        match word {
            "on" => Mark::On,
            "some" => Mark::Some,
            "off" => Mark::Off,
            "missing" => Mark::Missing,
            "firing" => Mark::Firing,
            "quiet" => Mark::Quiet,
            _ => Mark::Unknown,
        }
    }
}

/// One stage of a pinned item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinCell {
    pub stage: String,
    pub mark: Mark,
    /// Changed since the user looked, or a change request waits there.
    pub news: bool,
}

/// An item the user pinned to a worktree, shown for as long as it is pinned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub id: String,
    pub title: String,
    pub cells: Vec<PinCell>,
    /// It has a word of news on the heading.
    pub news: bool,
}

impl Pin {
    /// Its marks in stage order, or one `?` when nothing is known.
    pub fn marks(&self) -> String {
        if self.cells.iter().all(|c| c.mark == Mark::Unknown) {
            return "?".into();
        }
        self.cells.iter().map(|c| c.mark.glyph()).collect()
    }

    pub fn unknown(&self) -> bool {
        self.cells.is_empty() || self.cells.iter().any(|c| c.mark == Mark::Unknown)
    }
}

/// What team programs have to say (`docs/team-programs.md`): lines for the header, words
/// of news and the pinned items for a worktree's heading, by the worktree's path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TeamView {
    pub header: Vec<String>,
    pub words: std::collections::HashMap<String, Vec<String>>,
    pub pins: std::collections::HashMap<String, Vec<Pin>>,
}

impl TeamView {
    pub fn to_json(&self) -> serde_json::Value {
        let pins: serde_json::Map<String, serde_json::Value> = self
            .pins
            .iter()
            .map(|(k, list)| {
                let list: Vec<serde_json::Value> = list
                    .iter()
                    .map(|p| {
                        let cells: Vec<serde_json::Value> = p
                            .cells
                            .iter()
                            .map(|c| {
                                serde_json::json!({
                                    "stage": c.stage, "state": c.mark.word(), "news": c.news
                                })
                            })
                            .collect();
                        serde_json::json!({
                            "id": p.id, "title": p.title, "news": p.news, "cells": cells
                        })
                    })
                    .collect();
                (k.clone(), serde_json::Value::Array(list))
            })
            .collect();
        serde_json::json!({ "header": self.header, "words": self.words, "pins": pins })
    }

    pub fn from_json(v: &serde_json::Value) -> TeamView {
        let strings = |v: &serde_json::Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        };
        let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
        let pin = |p: &serde_json::Value| Pin {
            id: text(&p["id"]),
            title: text(&p["title"]),
            news: p["news"].as_bool().unwrap_or(false),
            cells: p["cells"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| PinCell {
                    stage: text(&c["stage"]),
                    mark: Mark::parse(c["state"].as_str().unwrap_or("")),
                    news: c["news"].as_bool().unwrap_or(false),
                })
                .collect(),
        };
        TeamView {
            header: strings(&v["header"]),
            words: v["words"]
                .as_object()
                .map(|m| m.iter().map(|(k, w)| (k.clone(), strings(w))).collect())
                .unwrap_or_default(),
            pins: v["pins"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, list)| {
                            let list = list.as_array().into_iter().flatten().map(pin);
                            (k.clone(), list.collect())
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The pinned items of the worktree whose group key is `key`, in the program's order.
    pub fn pins_of(&self, key: &str) -> &[Pin] {
        self.pins.get(key).map_or(&[], Vec::as_slice)
    }

    /// The words of the worktree whose group key is `key`.
    pub fn words_of(&self, key: &str) -> &[String] {
        self.words.get(key).map_or(&[], Vec::as_slice)
    }
}

/// Why `k` refuses on a tile without a terminal (#185).
pub const NO_NUMBER_HERE: &str = "no terminal here to number: start one first";

/// What the controls need to know of one tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub state: State,
    pub title: String,
    pub group: Group,
    /// Its pull request links a review thread, so `t` has somewhere to go.
    pub thread: bool,
    /// The key the user gave it, 0 to 9 (#185).
    pub number: Option<u8>,
    /// Remora starts it again after a restart, and its number with it.
    pub comes_back: bool,
}

/// The models `w` offers, after Claude Code's own default (no `--model`). Claude Code
/// takes these names as aliases for the newest of each. Fable stands last so the keys
/// that picked the others before it came still pick them.
pub const MODELS: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

/// What `default` (no `--model`) means, by group key (#145): in the worktree, and in a new
/// worktree off it, which has none of its untracked settings. Found by the host when a
/// picker opens; a worktree not in it shows `default` alone.
pub type Defaults = std::collections::HashMap<String, [String; 2]>;

/// A way to start an agent from a pasted link (`l`): the user's own rule, from
/// `launchers.json` in the state folder. The repository holds none: a team keeps its
/// skills and prompts there, not in remora.
#[derive(Clone, Debug, PartialEq)]
pub struct Launcher {
    pub label: String,
    /// The start of the link, literal, with holes like `{n}`. A hole takes one or more of
    /// `A-Z a-z 0-9 . _ -`. The link may go on after it.
    pub pattern: String,
    /// The first prompt, with `{url}`, `{text}` (the words after the link) and the holes.
    pub prompt: String,
    /// One of `MODELS`; None for Claude Code's own default.
    pub model: Option<&'static str>,
    /// The worktree whose `.remora/launchers.json` holds it; None for the user's own.
    /// It is offered only there.
    pub repo: Option<String>,
}

impl Launcher {
    /// The launchers of a `launchers.json`: a list of `{"label", "match", "prompt",
    /// "model"}`. An entry with a field missing, a hole not closed, or a model not in
    /// `MODELS` is left out.
    pub fn parse_all(value: &serde_json::Value) -> Vec<Launcher> {
        let one = |v: &serde_json::Value| {
            let text = |k: &str| v[k].as_str().map(str::to_string).filter(|t| !t.is_empty());
            let model = match v["model"].as_str() {
                None | Some("default") => None,
                Some(m) => Some(MODELS.iter().copied().find(|x| *x == m)?),
            };
            let l = Launcher {
                label: text("label")?,
                pattern: text("match")?,
                prompt: text("prompt")?,
                model,
                repo: text("repo"),
            };
            pieces(&l.pattern)?;
            Some(l)
        };
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(one)
            .collect()
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "label": self.label,
            "match": self.pattern,
            "prompt": self.prompt,
            "model": self.model.unwrap_or("default"),
            "repo": self.repo,
        })
    }

    /// The first prompt for this line (a link, then words if wanted), or None when the
    /// link does not fit the pattern.
    pub fn prompt_for(&self, line: &str) -> Option<String> {
        let line = line.trim();
        let (url, text) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let mut holes = vec![
            ("url".to_string(), url.to_string()),
            ("text".into(), text.trim().into()),
        ];
        let mut rest = url;
        for (literal, hole) in pieces(&self.pattern)? {
            rest = rest.strip_prefix(literal.as_str())?;
            if let Some(name) = hole {
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || "._-".contains(c)))
                    .unwrap_or(rest.len());
                if end == 0 {
                    return None;
                }
                holes.push((name, rest[..end].to_string()));
                rest = &rest[end..];
            }
        }
        // ponytail: one pass per hole, so a value that holds `{x}` may be filled again;
        // fine while the values are links and the user's own words.
        let mut prompt = self.prompt.clone();
        for (name, value) in holes {
            prompt = prompt.replace(&format!("{{{name}}}"), &value);
        }
        Some(prompt.trim().to_string())
    }
}

/// A pattern as literal text, each followed by the name of a hole (none after the last).
fn pieces(pattern: &str) -> Option<Vec<(String, Option<String>)>> {
    let mut out = Vec::new();
    let mut rest = pattern;
    while let Some(i) = rest.find('{') {
        let end = rest[i..].find('}')? + i;
        let name = &rest[i + 1..end];
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        out.push((rest[..i].to_string(), Some(name.to_string())));
        rest = &rest[end + 1..];
    }
    if rest.contains('}') {
        return None;
    }
    out.push((rest.to_string(), None));
    Some(out)
}

/// The launchers that take this line, with their prompts.
/// The launchers that take this line, for a worktree with group key `here`: the user's
/// own and those of that worktree's repository.
pub fn launches<'a>(
    launchers: &'a [Launcher],
    here: Option<&str>,
    line: &str,
) -> Vec<(&'a Launcher, String)> {
    launchers
        .iter()
        .filter(|l| l.repo.is_none() || l.repo.as_deref() == here)
        .filter_map(|l| Some((l, l.prompt_for(line)?)))
        .collect()
}

/// A worktree of the repository that is not on the board: remora did not make it, no
/// terminal of remora's worked in it, and nobody brought it in. Find (`/`) offers it.
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    /// Its folder's name.
    pub name: String,
    pub branch: Option<String>,
    /// Its group key (`hub::group_key`), which names it to the hub.
    pub key: String,
}

pub fn items<T: Tile>(tiles: &[T]) -> Vec<Item> {
    let item = |t: &T| Item {
        state: t.state(),
        title: t.title(),
        group: t.group(),
        thread: t.has_thread(),
        number: t.number(),
        comes_back: t.comes_back(),
    };
    tiles.iter().map(item).collect()
}

/// "~$1.42" for micro-dollars, "~$123" from 100 dollars on. Always with "~": it is an
/// estimate at list prices, not the bill.
pub fn usd(micro: u64) -> String {
    let usd = (micro as f64 / 10_000.0).round() / 100.0;
    format!("~${:.*}", if usd >= 100.0 { 0 } else { 2 }, usd)
}

pub trait Tile {
    fn title(&self) -> String;
    fn state(&self) -> State;
    /// A few words on the state: why the agent waits, or the tool it is using.
    fn note(&self) -> Option<String>;
    /// While an agent runs: what it cost so far in micro-dollars, `Some(None)` when that
    /// could not be read.
    fn cost(&self) -> Option<Option<u64>>;
    /// Where it works: folder and branch.
    fn place(&self) -> Option<String>;
    /// The state of what the work there produced: its pull request and checks.
    fn badge(&self) -> Option<Badge>;
    /// The same where room is short: the number and its most pressing word.
    fn short_badge(&self) -> Option<Badge>;
    /// The work it belongs to: its worktree, or failing that its folder.
    fn group(&self) -> Group;
    /// Columns and rows.
    fn grid(&self) -> (u16, u16);
    /// True when the grid never follows the window (a scripted session).
    fn fixed_size(&self) -> bool;
    fn screen(&self, f: &mut dyn FnMut(&vt100::Screen));
    /// True when its program lays out the whole screen (an editor, a monitor): its last
    /// lines alone would say nothing, so a tile keeps the miniature. Never for an agent.
    fn whole_screen(&self) -> bool {
        false
    }
    /// What its processes burn, in percent of one core, once that stayed above one core
    /// long enough to say (`resources::BUSY_SECS`).
    fn busy(&self) -> Option<u32> {
        None
    }
    /// The process outside remora that runs this folder's conversation (#103).
    fn outside(&self) -> Option<u32> {
        None
    }
    /// Its pull request links a review thread (`t`).
    fn has_thread(&self) -> bool {
        false
    }
    /// A worktree being made here: the step, and how long it has taken so far (ms).
    fn making(&self) -> Option<(String, u64)> {
        None
    }
    /// The key the user gave it, 0 to 9 (#185).
    fn number(&self) -> Option<u8> {
        None
    }
    /// Whether remora starts it again after a restart, and its number with it.
    fn comes_back(&self) -> bool {
        false
    }
}

/// Marked text in a terminal: first row and column, last row and column, in reading
/// order and both included.
pub type Span = ((u16, u16), (u16, u16));

/// How a badge should read at a glance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
    Wait,
    /// A team program's question to a person, while it is new (#146).
    News,
    Dim,
}

impl Tone {
    pub fn name(self) -> &'static str {
        match self {
            Tone::Good => "good",
            Tone::Bad => "bad",
            Tone::Wait => "wait",
            Tone::News => "news",
            Tone::Dim => "dim",
        }
    }

    pub fn parse(name: &str) -> Tone {
        [Tone::Good, Tone::Bad, Tone::Wait, Tone::News]
            .into_iter()
            .find(|t| t.name() == name)
            .unwrap_or(Tone::Dim)
    }
}

/// A few words on a tile about its pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    Left,
    Right,
    Up,
    Down,
    /// Zoom into the selected session.
    Open,
    /// Overview <-> focus.
    Toggle,
    /// Ask to close the selected session.
    Close,
    /// The answer to that question.
    Yes,
    /// The window is asked to close: quit, or ask first when agents are in a turn.
    Quit,
    /// Pick what the selected worktree stands under.
    Parent,
    /// Move the selected terminal so many places along its worktree: the first is the
    /// large tile.
    Move(i32),
    /// Move the band of the selected worktree one place among its siblings, up (-1) or
    /// down (1): with all that stands under it.
    MoveBand(i32),
    /// Any key that means nothing here. It still cancels a pending question.
    Other,
    /// Go to the next session that waits for the user; failing that, the next unseen one.
    Next,
    /// Start the user's shell in a new session.
    New,
    /// Start Claude Code in a new session, reporting to remora.
    Agent,
    /// A digit, 0 to 9: the terminal the user gave that number, else (while nobody has
    /// one) the worktree of that place on the board, from 1. Just after `Number`, the
    /// number to give.
    Jump(usize),
    /// Give the selected terminal a number: the next key says which (#185).
    Number,
    /// Scroll the terminal in focus back by this many pages (negative: forward).
    Scroll(i32),
    /// Mark text in the terminal in focus: from row and column to row and column of what
    /// it shows, both ends included.
    Select(u16, u16, u16, u16),
    /// Open the link at this row and column of the terminal in focus, if there is one
    /// (a click with Ctrl, or Cmd on macOS, that did not drag).
    Link(u16, u16),
    /// Copy the marked text; with nothing marked, all the terminal shows.
    Copy,
    /// To the terminal before or after this one in the same worktree.
    Sibling(i32),
    /// To the worktree before or after this one.
    Work(i32),
    /// Back to the terminal that was in focus before this one.
    Back,
    /// In focus: show the worktree's terminals side by side, or only the selected one.
    Beside,
    /// Split the window: one more view of the board, beside the one that takes the keys.
    Split,
    /// The keys go to the next view of the window, round and round.
    Across,
    /// The view that takes the keys gets the whole window again; the others close.
    Alone,
    /// Open the line that finds a terminal by a few letters.
    Find,
    /// Open the line that makes a new worktree.
    NewWork,
    /// Open the plan to remove the selected worktree, and the line for the word (#170).
    Remove,
    /// Open the list of worktrees that could go (#170 step 2).
    Worktrees,
    /// In that line: the next place the new worktree comes off from (`Base`).
    Base,
    /// Open the line that starts an agent from a pasted link, by the user's launchers.
    Launch,
    /// Open the review thread that the selected tile's pull request links to.
    Thread,
    /// Open the selected tile's pull request.
    Pr,
    /// Show every key there is, on the board and in a terminal, until the next key.
    Keys,
    /// Show or hide the small chart of remora's own load in the bottom line.
    Meter,
    /// A character typed into the open line, the last one taken back, the line left.
    Char(char),
    Erase,
    Cancel,
    /// A click at a point of the window.
    Click(f32, f32),
}

impl Cmd {
    /// One word of a command script as the commands it stands for: `type:fix+auth` is
    /// one character each, with `+` for a space.
    pub fn parse_steps(word: &str) -> Result<Vec<Cmd>, String> {
        match word.strip_prefix("type:") {
            Some(text) => Ok(text.replace('+', " ").chars().map(Cmd::Char).collect()),
            None => Ok(vec![Cmd::parse(word)?]),
        }
    }

    /// One word of a command script, as `remora shot --do` takes them.
    pub fn parse(word: &str) -> Result<Cmd, String> {
        Ok(match word {
            "left" => Cmd::Left,
            "right" => Cmd::Right,
            "up" => Cmd::Up,
            "down" => Cmd::Down,
            "open" => Cmd::Open,
            "toggle" => Cmd::Toggle,
            "close" => Cmd::Close,
            "yes" => Cmd::Yes,
            "quit" => Cmd::Quit,
            "parent" => Cmd::Parent,
            "other" => Cmd::Other,
            "next" => Cmd::Next,
            "new" => Cmd::New,
            "agent" => Cmd::Agent,
            "copy" => Cmd::Copy,
            "back" => Cmd::Back,
            "beside" => Cmd::Beside,
            "split" => Cmd::Split,
            "across" => Cmd::Across,
            "alone" => Cmd::Alone,
            "find" => Cmd::Find,
            "new-work" => Cmd::NewWork,
            "remove" => Cmd::Remove,
            "worktrees" => Cmd::Worktrees,
            "launch" => Cmd::Launch,
            "base" => Cmd::Base,
            "thread" => Cmd::Thread,
            "pr" => Cmd::Pr,
            "keys" => Cmd::Keys,
            "meter" => Cmd::Meter,
            "number" => Cmd::Number,
            "erase" => Cmd::Erase,
            "cancel" => Cmd::Cancel,
            _ => {
                if let Some(n) = word.strip_prefix("jump:") {
                    Cmd::Jump(n.parse().map_err(|_| format!("bad command {word}"))?)
                } else if let Some(at) = word.strip_prefix("select:") {
                    let cells: Vec<u16> = at.split(',').filter_map(|v| v.parse().ok()).collect();
                    match cells[..] {
                        [r1, c1, r2, c2] => Cmd::Select(r1, c1, r2, c2),
                        _ => return Err(format!("bad command {word}")),
                    }
                } else if let Some(at) = word.strip_prefix("link:") {
                    let cells: Vec<u16> = at.split(',').filter_map(|v| v.parse().ok()).collect();
                    match cells[..] {
                        [r, c] => Cmd::Link(r, c),
                        _ => return Err(format!("bad command {word}")),
                    }
                } else if let Some(n) = word.strip_prefix("sibling:") {
                    Cmd::Sibling(n.parse().map_err(|_| format!("bad command {word}"))?)
                } else if let Some(n) = word.strip_prefix("move:") {
                    Cmd::Move(n.parse().map_err(|_| format!("bad command {word}"))?)
                } else if let Some(n) = word.strip_prefix("band:") {
                    Cmd::MoveBand(n.parse().map_err(|_| format!("bad command {word}"))?)
                } else if let Some(n) = word.strip_prefix("work:") {
                    Cmd::Work(n.parse().map_err(|_| format!("bad command {word}"))?)
                } else if let Some(n) = word.strip_prefix("scroll:") {
                    Cmd::Scroll(n.parse().map_err(|_| format!("bad command {word}"))?)
                } else if let Some(at) = word.strip_prefix("click:") {
                    let (x, y) = at
                        .split_once(',')
                        .and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))
                        .ok_or(format!("bad command {word}, expected click:X,Y"))?;
                    Cmd::Click(x, y)
                } else {
                    return Err(format!("unknown command {word}"));
                }
            }
        })
    }
}

/// Where a new worktree comes off from: what the selected worktree has checked out (and
/// it stands under that one), what the repository's main worktree has checked out, or
/// origin's default branch, fetched first (both stand under the main worktree).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Base {
    #[default]
    Here,
    Main,
    Origin,
}

impl Base {
    /// The next one, round and round.
    pub fn next(self) -> Base {
        match self {
            Base::Here => Base::Main,
            Base::Main => Base::Origin,
            Base::Origin => Base::Here,
        }
    }

    /// As the browser view and `remora ctl` name it.
    pub fn name(self) -> &'static str {
        match self {
            Base::Here => "here",
            Base::Main => "main",
            Base::Origin => "origin",
        }
    }

    pub fn parse(text: &str) -> Option<Base> {
        [Base::Here, Base::Main, Base::Origin]
            .into_iter()
            .find(|b| b.name() == text)
    }
}

/// What `t` says on a tile whose pull request links to no review thread.
pub const NO_THREAD: &str =
    "no review thread: no pull request here, or no line in it that .remora/pr.json's thread_line names";

/// What `D` says in the browser view, which never removes a worktree.
pub const REMOVE_ELSEWHERE: &str =
    "removing a worktree works in the window, or with remora ctl remove-worktree";

/// What `W` says in the browser view: the list leads to removing, which it never does.
pub const WORKTREES_ELSEWHERE: &str =
    "the list of worktrees that could go is in the window, or remora ctl worktrees";

/// What `r` says on a tile with no pull request.
pub const NO_PR: &str = "no pull request here";

/// What a command asks of whoever owns the sessions. Everything else a command does
/// happens inside the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    None,
    /// Start a session: Claude Code when true, else the user's shell.
    Start(bool),
    /// Scroll the session at this index back by this many pages.
    Scroll(usize, i32),
    /// Start a session in the worktree of the dormant tile at this index (Claude Code
    /// when true) and put it in the tile's place.
    StartAt(usize, bool),
    /// Copy from the session at this index: the marked cells, or all it shows.
    Copy(usize, Option<Span>),
    /// Open the link at this row and column of the tile at this index (`url_at`).
    Link(usize, u16, u16),
    /// Make a new worktree from the line the user filled in (`Ui::submitted`), coming from
    /// the worktree of the tile at this index.
    NewWork(usize),
    /// Go back to the terminal that was in focus before.
    Back,
    /// Close the session at this index for good.
    Close(usize),
    /// Give the terminal at this index this number, or take it back if it has it (#185):
    /// `Hub::give_number`.
    Number(usize, u8),
    /// Quit remora: the user said yes to cutting off the turns that run.
    Quit,
    /// Put the worktree at this index of `Ui::others` on the board, and select its tile.
    BringIn(usize),
    /// What the worktree of the tile at this index stands under, as the user chose
    /// (`Ui::chosen_parent`).
    Parent(usize),
    /// Move the terminal at this index so many places along its worktree.
    Move(usize, i32),
    /// Move the band of the worktree of the tile at this index one place among its
    /// siblings (`band_moved`).
    MoveBand(usize, i32),
    /// Open the review thread of the pull request of the tile at this index. Without one, the
    /// user gets `NO_THREAD`.
    Thread(usize),
    /// The chart of remora's load was turned on (true) or off: keep the choice.
    Meter(bool),
    /// Open the pull request of the tile at this index. Without one, the user gets `NO_PR`.
    Pr(usize),
    /// Open a plan to remove the worktree of the tile at this index (`D`). A browser view
    /// says where that works instead.
    Remove(usize),
    /// The user typed a word for the open plan and pressed Enter (`Ui::submitted`).
    ConfirmRemove,
    /// The plan was closed.
    CancelRemove,
    /// Open the list of worktrees that could go (`W`). A browser view says where it is.
    Worktrees,
    /// The list was closed.
    CloseWorktrees,
    /// Open the plan to remove the worktree chosen in the list (`Ui::worktrees_pick`).
    RemoveListed,
}

/// What the window shows of a worktree the user asked to remove (#170): the plan, and
/// whether the word removes it now. The browser view never gets one: it says where
/// removing works instead.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemovalView {
    /// The group key of the worktree.
    pub key: String,
    /// The worktree's folder name, as the box heads it: it may not be on the board.
    pub name: String,
    /// The plan, line by line: the text, and whether it is against removing.
    pub lines: Vec<(String, bool)>,
    /// Typing the word and Enter removes it now.
    pub ready: bool,
    /// What happens instead of waiting for the word, and since how long (ms): reading
    /// what git says, checking again, removing.
    pub busy: Option<(String, u64)>,
    /// True while git removes it: Escape then only closes the view.
    pub removing: bool,
    /// Which plan this is: another number is another plan, which the box shows from
    /// its top, where a note says what changed.
    pub serial: u64,
}

/// One worktree in the list of those that could go (#170 step 2).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorktreeRow {
    /// As git names it: Enter opens its plan.
    pub path: String,
    pub name: String,
    /// Empty on a detached HEAD.
    pub branch: String,
    /// The folder it lives under, as it is (`shop/.claude/worktrees`, `~/src/shop-wt`).
    pub under: String,
    /// How long nothing happened in it (`34 d`); empty until read.
    pub idle: String,
    /// Its pull request (`#41 merged`), `PR ?` when that cannot be told; empty for none.
    pub pr: String,
    /// What it holds once read (`2.4 GB`), `reading` meanwhile; empty before.
    pub size: String,
    /// The first reason it cannot go; None: it could go.
    pub against: Option<String>,
    /// False until git was asked about it.
    pub read: bool,
}

/// The list of worktrees that could go, for the window.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct WorktreesView {
    /// Those that could go first, largest first.
    pub rows: Vec<WorktreeRow>,
    /// How many there are and could go, in how many repositories.
    pub head: String,
    /// What is still being read; None once all is.
    pub busy: Option<String>,
}

/// The user's choice of what a worktree stands under.
#[derive(Clone, Debug, PartialEq)]
pub enum Parent {
    /// No choice: remora's own rules decide.
    Automatic,
    /// At the top, whatever the rules would say.
    None,
    /// Under the group with this key.
    Group(String),
}

/// The text of a screen as it goes to the clipboard: the marked cells, or all that is shown,
/// without the blanks a terminal pads its lines and its end with.
pub fn copy_text(screen: &vt100::Screen, span: Option<Span>) -> String {
    let text = match span {
        Some(((r1, c1), (r2, c2))) => screen.contents_between(r1, c1, r2, c2 + 1),
        None => screen.contents(),
    };
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines.join("\n").trim_end().to_string()
}

/// The web link at a row and column of the screen, joined over the rows the terminal
/// wrapped it across. Only what `allowed_url` lets through.
pub fn url_at(screen: &vt100::Screen, links: &Links, row: u16, col: u16) -> Option<String> {
    links
        .at(screen, row, col)
        .or_else(|| text_url_at(screen, row, col))
}

/// The links a program marks with OSC 8 (`ESC ] 8 ; ; url ST`, text, `ESC ] 8 ; ; ST`),
/// as Claude Code does for "PR #123" in its footer: the url is not in the cells.
/// vt100 does not keep them, so they are noted as the sequences pass.
#[derive(Default)]
pub struct Links {
    open: Option<(String, (u16, u16))>,
    /// Row, first column, column after the last, url, and the text it marked.
    spans: Vec<(u16, u16, u16, String, String)>,
}

/// The text of a row's cells from column `a` up to `b`.
fn cells(screen: &vt100::Screen, row: u16, a: u16, b: u16) -> String {
    (a..b)
        .filter_map(|c| screen.cell(row, c))
        .map(|c| c.contents())
        .collect()
}

// Spans keep screen coordinates, so text that scrolls on leaves them behind: a span
// opens only while its cells still hold the very text it marked, so that a click on
// other text there never opens a link that is no longer shown.
const MAX_SPANS: usize = 64;

impl Links {
    fn at(&self, screen: &vt100::Screen, row: u16, col: u16) -> Option<String> {
        let (_, a, b, url, text) = self
            .spans
            .iter()
            .rev()
            .find(|(r, a, b, _, _)| *r == row && (*a..*b).contains(&col))?;
        let blank = screen
            .cell(row, col)
            .is_none_or(|c| c.contents().trim().is_empty());
        let same = cells(screen, row, *a, *b) == *text;
        (!blank && same && allowed_url(url)).then(|| url.clone())
    }

    /// The bytes that mark the links again on a parser just rebuilt from
    /// `screen.state_formatted()`, which leaves OSC 8 out (#143): each span that still holds
    /// its text is drawn over with the same cells between an OSC 8 open and close, and a
    /// link still open gets its open mark, so the text the program writes next joins it.
    /// Ends with the cursor and drawing attributes of `screen`, so the screen looks the
    /// same and goes on the same.
    pub fn replay(&self, screen: &vt100::Screen) -> Vec<u8> {
        let mut out = String::new();
        for (row, a, b, url, text) in &self.spans {
            if cells(screen, *row, *a, *b) != *text || !allowed_url(url) {
                continue;
            }
            out.push_str(&format!(
                "\x1b[m\x1b[{};{}H\x1b]8;;{url}\x1b\\",
                row + 1,
                a + 1
            ));
            draw_cells(&mut out, screen, *row, *a, *b);
            out.push_str("\x1b]8;;\x1b\\");
        }
        if let Some((url, (row, start))) = &self.open {
            let (here_row, here_col) = screen.cursor_position();
            if here_row == *row && here_col >= *start && allowed_url(url) {
                out.push_str(&format!(
                    "\x1b[m\x1b[{};{}H\x1b]8;;{url}\x1b\\",
                    row + 1,
                    start + 1
                ));
                draw_cells(&mut out, screen, *row, *start, here_col);
            }
        }
        if out.is_empty() {
            return Vec::new();
        }
        out.push_str(&screen.cursor_state_formatted());
        out.push_str(&screen.attributes_formatted());
        out.into_bytes()
    }
}

/// Draws cells `a..b` of `row` as they are, the cursor standing at `a` with cleared
/// attributes. Leaves the cursor after them, as writing them did.
fn draw_cells(out: &mut String, screen: &vt100::Screen, row: u16, a: u16, b: u16) {
    let cols = screen.size().1.get();
    let b = b.min(cols);
    if b > a {
        if let Some(cells) = screen.rows_formatted(a, b - a).nth(usize::from(row)) {
            out.push_str(&cells);
        }
    }
}

impl vt100::Callbacks for Links {
    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        let [b"8", _, uri @ ..] = params else {
            return;
        };
        let uri = uri.join(&b';');
        let here = screen.cursor_position();
        if let Some((url, (row, start))) = self.open.take() {
            if here.0 == row && here.1 > start {
                self.spans
                    .retain(|(r, a, b, _, _)| !(*r == row && *a < here.1 && start < *b));
                let text = cells(screen, row, start, here.1);
                self.spans.push((row, start, here.1, url, text));
                if self.spans.len() > MAX_SPANS {
                    self.spans.remove(0);
                }
            }
        }
        if !uri.is_empty() {
            self.open = Some((String::from_utf8_lossy(&uri).into_owned(), here));
        }
    }
}

fn text_url_at(screen: &vt100::Screen, row: u16, col: u16) -> Option<String> {
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    if row >= rows || col >= cols {
        return None;
    }
    // The whole logical line: up while the row above ran on into this one, down while
    // this one runs on.
    let mut first = row;
    while first > 0 && screen.row_wrapped(first - 1) {
        first -= 1;
    }
    let mut last = row;
    while last + 1 < rows && screen.row_wrapped(last) {
        last += 1;
    }
    // Its characters, each with the cell it stands in.
    let mut chars: Vec<(char, (u16, u16))> = Vec::new();
    for r in first..=last {
        for c in 0..cols {
            let Some(cell) = screen.cell(r, c) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let text = cell.contents();
            let mut it = text.chars();
            let ch = it.next().unwrap_or(' ');
            chars.push((ch, (r, c)));
        }
    }
    let line: String = chars.iter().map(|(ch, _)| *ch).collect();
    let at = chars.iter().position(|(_, cell)| *cell == (row, col))?;
    let text: Vec<char> = line.chars().collect();
    for start in (0..=at).rev() {
        let rest: String = text[start..].iter().take(8).collect();
        if !(rest.starts_with("https://") || rest.starts_with("http://")) {
            continue;
        }
        let mut end = start;
        while end < text.len() && !ends_link(text[end]) {
            end += 1;
        }
        // Punctuation after a link belongs to the sentence; a `)` only when unopened.
        while end > start {
            let last = text[end - 1];
            let opened = |o: char, c: char| {
                let s = &text[start..end];
                s.iter().filter(|x| **x == o).count() >= s.iter().filter(|x| **x == c).count()
            };
            let drop = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' => true,
                ')' => !opened('(', ')'),
                ']' => !opened('[', ']'),
                _ => false,
            };
            if !drop {
                break;
            }
            end -= 1;
        }
        if at >= end {
            return None;
        }
        let url: String = text[start..end].iter().collect();
        return allowed_url(&url).then_some(url);
    }
    None
}

fn ends_link(ch: char) -> bool {
    ch.is_whitespace() || ch.is_control() || matches!(ch, '<' | '>' | '"' | '`' | '{' | '}' | '|')
}

/// A link remora opens: `http` or `https` with a host, no whitespace or control
/// character, at most 4096 bytes. Nothing else, so a click can never run anything.
pub fn allowed_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let host = rest.map(|r| r.split(['/', '?', '#']).next().unwrap_or(""));
    url.len() <= 4096
        && host.is_some_and(|h| !h.is_empty() && !h.starts_with(':') && !h.contains('@'))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Pasted text as the program in a terminal expects it.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        // The end mark inside the text would end the paste early.
        let clean = text.replace("\x1b[201~", "");
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// The bands of the board in order, each with its depth, as `hub::tree` makes them.
pub fn bands(items: &[Item]) -> Vec<(String, u8)> {
    let mut bands: Vec<(String, u8)> = Vec::new();
    for item in items {
        if !bands.iter().any(|(k, _)| *k == item.group.key) {
            bands.push((item.group.key.clone(), item.group.depth));
        }
    }
    bands
}

/// The band keys in a new order: the band of `key` one place toward `step` (up below
/// 0, down above), with all that stands under it, past the next band of the same parent.
/// None at either end of its parent's bands, or where there is no such band.
pub fn band_moved(bands: &[(String, u8)], key: &str, step: i32) -> Option<Vec<String>> {
    let at = bands.iter().position(|(k, _)| k == key)?;
    let depth = bands[at].1;
    // Where the band that starts at `i` ends: what stands under it follows, deeper.
    let end = |i: usize| {
        let under = bands[i + 1..].iter().take_while(|(_, d)| *d > bands[i].1);
        i + 1 + under.count()
    };
    // The two bands that change places, the first one up: from `a`, then from `b`.
    let (a, b) = match step.signum() {
        -1 => {
            // The band before at the same depth; a shallower one is the parent.
            let before = (0..at).rev().find(|i| bands[*i].1 <= depth)?;
            (before, at)
        }
        1 => (at, end(at)),
        _ => return None,
    };
    if bands.get(b)?.1 != depth || bands[a].1 != depth {
        return None;
    }
    let mut keys: Vec<String> = bands.iter().map(|(k, _)| k.clone()).collect();
    keys[a..end(b)].rotate_left(b - a);
    Some(keys)
}

/// What the window and the browser tab are called: it says how many terminals wait, so the
/// answer is in sight even when remora is not.
pub fn window_title(states: &[State]) -> String {
    match states.iter().filter(|s| **s == State::NeedsYou).count() {
        0 => "remora".to_string(),
        1 => "1 needs you \u{b7} remora".to_string(),
        n => format!("{n} need you \u{b7} remora"),
    }
}

/// The most of a name the browser tab takes; a tab shows far less anyway.
const TAB_NAME_MAX: usize = 60;

/// What the browser tab is called with a session selected: how many need you, short and
/// first so that a narrow tab still says it, then the selected session's name (`tab_name`).
/// Without a name, `window_title`. The name comes from terminal output: control
/// characters go, runs of whitespace become one space, and a long one is cut.
pub fn tab_title(states: &[State], name: Option<&str>) -> String {
    let words: String = name
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut name = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.chars().count() > TAB_NAME_MAX {
        name = name.chars().take(TAB_NAME_MAX - 1).collect::<String>();
        name = format!("{}\u{2026}", name.trim_end());
    }
    if name.is_empty() {
        return window_title(states);
    }
    match states.iter().filter(|s| **s == State::NeedsYou).count() {
        0 => format!("{name} \u{b7} remora"),
        n => format!("({n}) {name} \u{b7} remora"),
    }
}

/// The name of a tile as the board shows it: its terminal's title, or the worktree's name
/// for a worktree with no terminal.
pub fn tab_name(item: &Item) -> &str {
    match item.state {
        State::Dormant => &item.group.name,
        _ => &item.title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_says_who_needs_you_first_then_the_selected_name() {
        let two = [State::NeedsYou, State::Idle, State::NeedsYou];
        let calm = [State::Idle, State::Working];
        let name = Some("PR #12627 annual usage window");
        assert_eq!(
            tab_title(&two, name),
            "(2) PR #12627 annual usage window \u{b7} remora"
        );
        assert_eq!(
            tab_title(&calm, name),
            "PR #12627 annual usage window \u{b7} remora"
        );
        // No selection, or a blank name: as before.
        assert_eq!(tab_title(&two, None), "2 need you \u{b7} remora");
        assert_eq!(tab_title(&calm, None), "remora");
        assert_eq!(
            tab_title(&[State::NeedsYou], Some(" \t\x1b ")),
            "1 needs you \u{b7} remora"
        );
        // What a terminal set as its title is cleaned and cut.
        assert_eq!(
            tab_title(&calm, Some("  agent:\x07 fix\n\tthe  build ")),
            "agent: fix the build \u{b7} remora"
        );
        let long = "word ".repeat(30);
        let title = tab_title(&calm, Some(&long));
        let shown = title.strip_suffix(" \u{b7} remora").unwrap();
        assert_eq!(shown.chars().count(), TAB_NAME_MAX);
        assert!(shown.ends_with("word\u{2026}"), "{shown}");
    }

    #[test]
    fn a_tile_without_a_terminal_is_named_by_its_worktree() {
        let group = Group {
            key: "/src/docs".into(),
            name: "docs".into(),
            branch: Some("docs/guide".into()),
            depth: 0,
        };
        let mut item = Item {
            state: State::Dormant,
            title: String::new(),
            group,
            thread: false,
            number: None,
            comes_back: false,
        };
        assert_eq!(tab_name(&item), "docs");
        item.state = State::Idle;
        item.title = "shell".into();
        assert_eq!(tab_name(&item), "shell");
    }

    #[test]
    fn a_band_moves_past_its_siblings_with_what_stands_under_it() {
        let bands: Vec<(String, u8)> = [
            ("shop", 0),
            ("shop-auth", 1),
            ("shop-auth-tests", 2),
            ("shop-ui", 1),
            ("billing", 0),
            ("docs", 0),
        ]
        .iter()
        .map(|(k, d)| (k.to_string(), *d))
        .collect();
        let moved = |key, step| band_moved(&bands, key, step).map(|keys| keys.join(" "));
        // At the top level the whole family goes.
        let family_down = "billing shop shop-auth shop-auth-tests shop-ui docs";
        assert_eq!(moved("billing", -1).as_deref(), Some(family_down));
        assert_eq!(moved("shop", 1).as_deref(), Some(family_down));
        assert_eq!(
            moved("docs", -1).as_deref(),
            Some("shop shop-auth shop-auth-tests shop-ui docs billing")
        );
        // Under a parent, only among the worktrees of that parent, with its own.
        assert_eq!(
            moved("shop-auth", 1).as_deref(),
            Some("shop shop-ui shop-auth shop-auth-tests billing docs")
        );
        assert_eq!(moved("shop-ui", -1), moved("shop-auth", 1));
        // At either end nothing moves; never out from under the parent.
        assert_eq!(moved("shop", -1), None);
        assert_eq!(moved("docs", 1), None);
        assert_eq!(moved("shop-auth", -1), None);
        assert_eq!(moved("shop-ui", 1), None);
        assert_eq!(moved("shop-auth-tests", -1), None);
        assert_eq!(moved("shop-auth-tests", 1), None);
        assert_eq!(moved("nowhere", 1), None);
        assert_eq!(moved("billing", 0), None);
    }

    #[test]
    fn a_launcher_takes_the_links_its_pattern_fits_and_fills_the_prompt() {
        let all = Launcher::parse_all(&serde_json::json!([
            {"label": "Help", "match": "https://chat.example.com/t/", "prompt": "/thread-helper {url} {text}"},
            {"label": "Steward", "match": "https://code.example.com/acme/shop/pull/{n}", "prompt": "/steward {n}", "model": "opus", "repo": "/w/shop"},
            {"label": "no prompt", "match": "https://x.example/"},
            {"label": "bad model", "match": "https://x.example/", "prompt": "p", "model": "gpt"},
            {"label": "open hole", "match": "https://x.example/{n", "prompt": "p"},
        ]));
        assert_eq!(all.len(), 2, "broken entries are left out: {all:?}");
        let fits = |line: &str| -> Vec<(String, String)> {
            launches(&all, Some("/w/shop"), line)
                .into_iter()
                .map(|(l, p)| (l.label.clone(), p))
                .collect()
        };
        assert_eq!(
            fits("https://chat.example.com/t/C1/p2  please   look"),
            [(
                "Help".into(),
                "/thread-helper https://chat.example.com/t/C1/p2 please   look".into()
            )]
        );
        assert_eq!(
            fits("https://code.example.com/acme/shop/pull/42/files"),
            [("Steward".into(), "/steward 42".into())],
            "the link may go on after the pattern"
        );
        assert_eq!(all[1].model, Some("opus"));
        let link = "https://code.example.com/acme/shop/pull/42";
        assert!(
            launches(&all, Some("/w/blog"), link).is_empty(),
            "a repository's launcher is offered only in its own worktree"
        );
        assert!(
            fits("https://code.example.com/acme/shop/pull/").is_empty(),
            "an empty hole"
        );
        assert!(fits("https://elsewhere.example/").is_empty());
        assert!(fits("").is_empty());
    }

    fn screen(cols: u16, text: &str) -> vt100::Parser {
        let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap();
        let mut p = vt100::Parser::new(nz(6), nz(cols), 0);
        p.process(text.as_bytes());
        p
    }

    #[test]
    fn a_link_marked_with_osc_8_opens_from_its_text() {
        let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap();
        let mut p = vt100::Parser::new_with_callbacks(nz(3), nz(30), 0, Links::default());
        p.process(b"x \x1b]8;;https://example.com/pull/7\x1b\\PR #7\x1b]8;;\x1b\\ y");
        let at = |c| url_at(p.screen(), p.callbacks(), 0, c);
        let url = Some("https://example.com/pull/7".to_string());
        assert_eq!(at(2), url, "first letter");
        assert_eq!(at(5), url, "last letter");
        assert_eq!(at(0), None, "before");
        assert_eq!(at(7), None, "after");
        // The text scrolls on and other text takes its cells: that is no link.
        p.process(b"\r\x1b[2Kx other text here");
        assert_eq!(url_at(p.screen(), p.callbacks(), 0, 3), None);
    }

    /// What a new browser viewer gets: the snapshot plus `replay`, fed to a fresh parser.
    fn rebuilt(p: &vt100::Parser<Links>) -> vt100::Parser<Links> {
        let (rows, cols) = p.screen().size();
        let mut fresh = vt100::Parser::new_with_callbacks(rows, cols, 0, Links::default());
        fresh.process(p.screen().state_formatted().as_bytes());
        fresh.process(&p.callbacks().replay(p.screen()));
        fresh
    }

    /// The rebuilt screen is the same as the one it was rebuilt from.
    fn same_screen(a: &vt100::Screen, b: &vt100::Screen) {
        assert_eq!(a.contents_formatted(), b.contents_formatted(), "cells");
        assert_eq!(a.cursor_position(), b.cursor_position(), "cursor");
        assert_eq!(
            a.attributes_formatted(),
            b.attributes_formatted(),
            "attributes"
        );
        assert_eq!(a.hide_cursor(), b.hide_cursor(), "cursor shown");
    }

    #[test]
    fn a_new_viewer_gets_the_osc_8_links_of_the_screen() {
        let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap();
        let mut p = vt100::Parser::new_with_callbacks(nz(4), nz(30), 0, Links::default());
        p.process(
            b"x \x1b[1;33m\x1b]8;;https://example.com/pull/7\x1b\\PR #7\x1b]8;;\x1b\\\x1b[m y\r\n\
              \x1b]8;;https://example.com/b\x1b\\b\x1b]8;;\x1b\\\r\n\x1b[4mtyped",
        );
        // Without the replay, a fresh parser knows no link (the bug).
        let (rows, cols) = p.screen().size();
        let mut plain = vt100::Parser::new_with_callbacks(rows, cols, 0, Links::default());
        plain.process(p.screen().state_formatted().as_bytes());
        assert_eq!(url_at(plain.screen(), plain.callbacks(), 0, 3), None);

        let fresh = rebuilt(&p);
        let at = |r, c| url_at(fresh.screen(), fresh.callbacks(), r, c);
        let pr = Some("https://example.com/pull/7".to_string());
        assert_eq!(at(0, 2), pr, "first letter");
        assert_eq!(at(0, 6), pr, "last letter");
        assert_eq!(at(0, 1), None, "before");
        assert_eq!(at(0, 7), None, "after");
        assert_eq!(
            at(1, 0).as_deref(),
            Some("https://example.com/b"),
            "second row"
        );
        same_screen(p.screen(), fresh.screen());
        // The program goes on writing where it was, in its attributes.
        let mut fresh = fresh;
        p.process(b" more\x1b[2;1Hz");
        fresh.process(b" more\x1b[2;1Hz");
        same_screen(p.screen(), fresh.screen());
    }

    #[test]
    fn a_new_viewer_gets_no_link_whose_text_is_gone() {
        let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap();
        let mut p = vt100::Parser::new_with_callbacks(nz(3), nz(30), 0, Links::default());
        p.process(b"x \x1b]8;;https://example.com/pull/7\x1b\\PR #7\x1b]8;;\x1b\\ y");
        p.process(b"\r\x1b[2Kx other text here");
        let fresh = rebuilt(&p);
        assert_eq!(url_at(fresh.screen(), fresh.callbacks(), 0, 3), None);
        assert!(
            p.callbacks().replay(p.screen()).is_empty(),
            "nothing to send"
        );
        same_screen(p.screen(), fresh.screen());
    }

    #[test]
    fn a_link_at_the_end_of_a_row_comes_back_whole() {
        // The span ends in the last column: the cursor waits there to wrap.
        let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap();
        let mut p = vt100::Parser::new_with_callbacks(nz(3), nz(10), 0, Links::default());
        p.process("ab\x1b]8;;https://example.com/x\x1b\\PR #7 \u{4e2d}\x1b]8;;\x1b\\".as_bytes());
        assert_eq!(p.screen().cursor_position(), (0, 10), "waits to wrap");
        let mut fresh = rebuilt(&p);
        let url = Some("https://example.com/x".to_string());
        assert_eq!(url_at(fresh.screen(), fresh.callbacks(), 0, 2), url);
        assert_eq!(
            url_at(fresh.screen(), fresh.callbacks(), 0, 8),
            url,
            "wide letter"
        );
        same_screen(p.screen(), fresh.screen());
        // The next letter wraps in both.
        p.process(b"z");
        fresh.process(b"z");
        same_screen(p.screen(), fresh.screen());
        assert!(fresh.screen().row_wrapped(0));
    }

    #[test]
    fn a_link_still_open_for_a_new_viewer_closes_on_its_text() {
        let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap();
        let mut p = vt100::Parser::new_with_callbacks(nz(3), nz(30), 0, Links::default());
        p.process(b"x \x1b]8;;https://example.com/pull/7\x1b\\PR");
        let mut fresh = rebuilt(&p);
        same_screen(p.screen(), fresh.screen());
        p.process(b" #7\x1b]8;;\x1b\\ y");
        fresh.process(b" #7\x1b]8;;\x1b\\ y");
        let url = Some("https://example.com/pull/7".to_string());
        assert_eq!(url_at(fresh.screen(), fresh.callbacks(), 0, 2), url);
        assert_eq!(url_at(fresh.screen(), fresh.callbacks(), 0, 6), url);
        same_screen(p.screen(), fresh.screen());
    }

    #[test]
    fn a_link_opens_whole_also_where_the_terminal_wrapped_it() {
        // 20 columns: the link runs over three rows.
        let p = screen(20, "see https://example.com/a/very/long/path?x=1, ok");
        let s = p.screen();
        let whole = Some("https://example.com/a/very/long/path?x=1".to_string());
        assert_eq!(
            url_at(s, &Links::default(), 0, 4),
            whole,
            "its first letter"
        );
        assert_eq!(
            url_at(s, &Links::default(), 1, 0),
            whole,
            "on the wrapped row"
        );
        assert_eq!(url_at(s, &Links::default(), 2, 3), whole, "on the last row");
        assert_eq!(url_at(s, &Links::default(), 0, 1), None, "the word before");
        assert_eq!(
            url_at(s, &Links::default(), 2, 4),
            None,
            "the comma after it is not part of it"
        );
        assert_eq!(url_at(s, &Links::default(), 5, 0), None, "an empty row");
        assert_eq!(
            url_at(s, &Links::default(), 9, 0),
            None,
            "outside the screen"
        );
        // A line break the program wrote ends the link; that is not a wrap.
        let p = screen(40, "https://example.com/a\r\nb");
        assert_eq!(url_at(p.screen(), &Links::default(), 1, 0), None);
        assert_eq!(
            url_at(p.screen(), &Links::default(), 0, 0).as_deref(),
            Some("https://example.com/a")
        );
    }

    #[test]
    fn only_web_links_with_a_host_open() {
        let at = |text: &str| url_at(screen(80, text).screen(), &Links::default(), 0, 2);
        assert_eq!(
            at("(https://a.example/x_(y))").as_deref(),
            Some("https://a.example/x_(y)")
        );
        assert_eq!(
            at("(https://a.example/x)").as_deref(),
            Some("https://a.example/x")
        );
        assert_eq!(
            at("<http://localhost:3000/>").as_deref(),
            Some("http://localhost:3000/")
        );
        assert_eq!(at("file:///etc/passwd"), None);
        assert_eq!(at("javascript:alert(1)"), None);
        assert_eq!(at("ssh://host/x"), None);
        assert_eq!(at("https:///nohost"), None);
        assert!(!allowed_url("https://user@evil.example/"));
        assert!(!allowed_url(&format!(
            "https://a.example/{}",
            "x".repeat(4100)
        )));
        assert!(allowed_url("https://example.com"));
    }
}
