//! What is on screen: an overview of all sessions as live tiles, and one session in focus.
//! Both are the same card at different sizes, so moving between them is a zoom.

use crate::board::{
    items, launches, usd, Badge, Base, Cmd, Effect, Item, Launcher, Other, Parent, Pin, Span,
    State, Tile, Tone, MODELS,
};
use crate::preview::tail;
use crate::render::{cursor_of, fit_px, Metrics, Renderer, DEFAULT_BG};

pub const BACKDROP: [u8; 3] = [0x0c, 0x0c, 0x0f];
const STRIP: [u8; 3] = [0x1f, 0x1f, 0x26];
const BORDER: [u8; 3] = [0x2a, 0x2a, 0x33];
const SELECTED: [u8; 3] = [0xd0, 0xd0, 0xd8];
const TEXT: [u8; 3] = [0xd8, 0xd8, 0xd8];
const DIM: [u8; 3] = [0x7c, 0x7c, 0x88];
/// The box of a terminal's own number (#185): bright, and no hue.
const NUMBER_BOX: [u8; 3] = [0xe6, 0xe6, 0xea];
const NUMBER_TEXT: [u8; 3] = [0x16, 0x16, 0x1a];

const BASE_PX: f32 = 15.0;
/// The smallest text a tile shows a miniature in, before scaling. Under it the tile shows
/// the terminal's last lines at the size of its title instead (#182).
const READABLE_PX: f32 = 9.0;
/// The least columns and lines worth reading: a tile with fewer keeps the miniature.
const READABLE_GRID: (usize, usize) = (16, 3);
const ZOOM_MS: f32 = 170.0;
/// The smallest miniature drawn, in pixels: smaller, a letter is a dot or nothing. A tile
/// with room for neither this nor the last lines shows only its title.
const MINIATURE_PX: f32 = 2.0;

/// What a card shows of its terminal.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Body {
    /// The screen at this font size.
    Miniature(f32),
    /// The last lines, so many columns across and lines down, at the size of the title.
    Lines(usize, usize),
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Overview,
    Focus,
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn lerp(self, to: Rect, t: f32) -> Rect {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Rect {
            x: f(self.x, to.x),
            y: f(self.y, to.y),
            w: f(self.w, to.w),
            h: f(self.h, to.h),
        }
    }

    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

const NEED: [u8; 3] = [0xe8, 0x5d, 0x52];
/// News: something changed that the user did not do. The colour of "unseen".
const NEWS: [u8; 3] = [0x7a, 0xa6, 0xda];
/// Where a terminal was drawn: corner, cell width and height, rows and columns.
type Drawn = (f32, f32, f32, f32, u16, u16);

/// Behind marked text.
const MARK: [u8; 3] = [0x5a, 0x8c, 0xd8];
/// Words an input method is still putting together: plain text on a quiet ground, no
/// light's colour, as they say nothing about the agent.
const PREEDIT: [u8; 3] = [0xe6, 0xe6, 0xe6];
const PREEDIT_BG: [u8; 3] = [0x38, 0x38, 0x42];

fn light(state: State) -> [u8; 3] {
    match state {
        State::NeedsYou => NEED,
        State::Working => [0xe7, 0xc5, 0x47],
        State::Unseen => NEWS,
        State::Idle | State::Ended | State::Dormant => [0x5c, 0x5c, 0x66],
    }
}

/// Quiet hues that tell worktrees apart (#104, decision 79): at least 30 degrees from every hue a state
/// or a badge uses (red, orange, yellow, green, blue), and dull, so they never read as
/// a light. Only ever a thin strip at the left edge, never text or a tint.
const WORKTREE_HUES: [[u8; 3]; 3] = [
    // Apart in brightness as well as hue, so they tell apart at a few pixels: light,
    // dark, light.
    [0x70, 0xb8, 0xa8], // mint
    [0x62, 0x5a, 0x96], // violet
    [0xc8, 0x80, 0xc0], // pink
];

/// The hue of the worktree at this place on the board, counted from 0: by place, not
/// by name, so two worktrees next to each other never share one.
fn worktree_hue(place: usize) -> [u8; 3] {
    WORKTREE_HUES[place % WORKTREE_HUES.len()]
}

/// The place on the board of the worktree that item `i` stands in, counted from 0:
/// the same count as the worktree's number, less one.
fn worktree_place(items: &[Item], i: usize) -> usize {
    (1..=i.min(items.len().saturating_sub(1)))
        .filter(|k| items[*k].group.key != items[k - 1].group.key)
        .count()
}

/// What the heading of a worktree being made says (#112): the step, dots that move once
/// a second, and how long it has taken, so slow and stuck look different. Grey: making
/// a worktree is not an agent at work.
fn making_words(step: &str, ms: u64) -> String {
    let secs = ms / 1000;
    let dots = "\u{b7}".repeat(1 + (secs % 3) as usize);
    format!("{step} {dots:<3} {secs} s")
}

fn word(state: State) -> &'static str {
    match state {
        State::NeedsYou => "needs you",
        State::Working => "working",
        State::Unseen => "unseen",
        State::Idle => "idle",
        State::Ended => "ended",
        State::Dormant => "no terminal",
    }
}

/// The states from most to least pressing: a worktree shows the first one any of its
/// terminals is in.
const URGENCY: [State; 6] = [
    State::NeedsYou,
    State::Unseen,
    State::Working,
    State::Idle,
    State::Ended,
    State::Dormant,
];

/// The layout of the overview.
struct Plan {
    /// One per tile: its miniature, or for a worktree without a terminal its heading.
    rects: Vec<Rect>,
    /// One per worktree: its first tile, how many it has, and where its heading goes.
    heads: Vec<(usize, usize, Rect)>,
    /// Behind each family with children (a worktree and all under it): one band, so a
    /// family that wraps over lines still reads as one.
    bands: Vec<Rect>,
}

/// How many small tiles the first terminal of a worktree spans, each way.
const LEAD: usize = 2;

/// How a worktree's terminals stand in its block, counted in small tiles. The first one
/// is the lead: `LEAD` by `LEAD`, so every worktree has one tile the eye finds first.
/// The others fill the rows beside it, then whole rows below.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Block {
    /// Small tiles across the whole block.
    across: usize,
    /// Small tiles in each row beside the lead.
    side: usize,
    /// Rows of small tiles under the lead.
    below: usize,
}

impl Block {
    fn new(count: usize, per_line: usize) -> Block {
        let extras = count.saturating_sub(1);
        let across = (LEAD + extras.div_ceil(LEAD)).min(per_line.max(LEAD));
        let side = across - LEAD;
        let below = extras.saturating_sub(LEAD * side).div_ceil(across);
        Block {
            across,
            side,
            below,
        }
    }

    /// Column, row and span (each way) of the block's `k`-th terminal.
    fn cell(&self, k: usize) -> (usize, usize, usize) {
        let Some(k) = k.checked_sub(1) else {
            return (0, 0, LEAD);
        };
        match k.checked_sub(LEAD * self.side) {
            None => (LEAD + k % self.side, k / self.side, 1),
            Some(j) => (j % self.across, LEAD + j / self.across, 1),
        }
    }
}

/// The name of the worktree each tile's worktree stands under; None at the top. From
/// the board order, in which a worktree follows the one it stands under. At any depth the
/// direct parent (decision 84, in place of 66).
pub fn parent_names(items: &[Item]) -> Vec<Option<String>> {
    let mut stack: Vec<(u8, String)> = Vec::new();
    let mut out = Vec::with_capacity(items.len());
    let (mut key, mut parent): (Option<&str>, Option<String>) = (None, None);
    for item in items {
        let group = &item.group;
        if key != Some(group.key.as_str()) {
            while stack.last().is_some_and(|(depth, _)| *depth >= group.depth) {
                stack.pop();
            }
            // The direct parent at any depth (decision 84, in place of 66): the family's
            // root was the same on nearly every deep heading, and the band already says
            // which family a worktree is in.
            parent = match group.depth {
                0 => None,
                _ => stack.last().map(|(_, name)| name.clone()),
            };
            stack.push((group.depth, group.name.clone()));
            key = Some(group.key.as_str());
        }
        out.push(parent.clone());
    }
    out
}

/// `parent › name`, or the name alone at the top.
pub fn full_name(name: &str, parent: Option<&str>) -> String {
    match parent {
        Some(parent) => format!("{parent} \u{203a} {name}"),
        None => name.to_string(),
    }
}

/// What a heading has room for, in characters: the parent (clipped, or not at all), the
/// name, and whether the rest (branch, then pull request, `rest` long) fits after it.
/// The name comes first. When room is short the parent gives way first, but only down
/// to a stub one can still read (`PARENT_STUB`); below that the rest goes, then the
/// parent shrinks further.
fn heading_fit(
    room: usize,
    name: &str,
    parent: Option<&str>,
    rest: usize,
) -> (Option<String>, String, bool) {
    let name = clip(name, room);
    let used = name.chars().count() + 2;
    let Some(parent) = parent else {
        return (None, name, used + rest <= room);
    };
    let len = parent.chars().count();
    // ` › ` after the parent.
    let room_for = |rest: usize| room.saturating_sub(used + rest + 3);
    let stub = len.min(PARENT_STUB);
    let (keep, with_rest) = if room_for(rest) >= stub {
        (len.min(room_for(rest)), true)
    } else {
        (len.min(room_for(0)), false)
    };
    // One letter and the ellipsis at least, or the whole of a short name.
    let parent = (keep >= 2 || (keep > 0 && keep == len)).then(|| clip(parent, keep));
    (parent, name, with_rest)
}

/// The shortest a worktree's name is clipped to, to make room for its pull request.
const NAME_STUB: usize = 10;

/// The shortest a parent name is clipped to before the branch gives way.
const PARENT_STUB: usize = 6;

/// The line the user types into.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    /// True to find a terminal, false to make a new worktree.
    pub find: bool,
    /// True to pick what the selected worktree stands under (then `find` is false).
    pub parent: bool,
    /// True to start an agent: the text is its first prompt, if any. `at` names the
    /// tile without a terminal it starts in; None for beside the selected terminal.
    pub agent: bool,
    /// True to start an agent from a pasted link by a launcher (`l`); `at` as for `agent`.
    pub launch: bool,
    /// True to type the word that removes the selected worktree (`D`, #170); its plan
    /// shows above the line (`Ui::removal`).
    pub remove: bool,
    /// True for the list of worktrees that could go (`W`, #170 step 2): the arrows
    /// choose, Enter opens the plan to remove the one chosen (`Ui::worktrees`).
    pub worktrees: bool,
    pub at: Option<usize>,
    pub text: String,
    /// Which of the matches Enter goes to.
    pub pick: usize,
    /// For a new worktree or agent: the model it starts with, 0 for Claude Code's own
    /// default, else 1 + an index into `MODELS`.
    pub model: usize,
    /// For a new worktree: where it comes off from. Each line starts at `Base::Here`.
    pub base: Base,
}

impl Input {
    /// The line of the list of worktrees that could go.
    pub fn worktrees() -> Input {
        Input {
            find: false,
            parent: false,
            agent: false,
            launch: false,
            remove: false,
            worktrees: true,
            at: None,
            text: String::new(),
            pick: 0,
            model: 0,
            base: Base::Here,
        }
    }

    /// The model chosen, as `--model` takes it; None for Claude Code's own default.
    pub fn model_name(&self) -> Option<&'static str> {
        self.model
            .checked_sub(1)
            .and_then(|i| MODELS.get(i).copied())
    }
}

/// The light itself: hollow where nothing runs.
fn mark(state: State) -> &'static str {
    match state {
        State::Dormant => "\u{25cb}",
        _ => "\u{25cf}",
    }
}

/// Behind the worktree in focus among the lights: a step up from the strip.
const HERE_BAND: [u8; 3] = [0x34, 0x34, 0x40];

/// The lights at the right end of a strip in focus: every terminal, standing together by
/// worktree. Hue says only the state, so "here" is said the way the board says it, in
/// bright neutral: a band behind this worktree, a line under this terminal (decision 74).
struct Lights {
    /// Text and colour, in order.
    pieces: Vec<(&'static str, [u8; 3])>,
    /// The pieces the band spans: from the first to before the second.
    band: (usize, usize),
    /// The piece that is this terminal's light.
    here: usize,
    /// The pieces that are the lights of terminals another view of the window has open.
    open: Vec<usize>,
}

impl Lights {
    fn new(items: &[Item], index: usize, elsewhere: &[usize]) -> Lights {
        let mut pieces = Vec::new();
        let mut open = Vec::new();
        let (mut band, mut here) = ((0, 0), 0);
        let key = &items[index].group.key;
        for (i, item) in items.iter().enumerate() {
            let ours = item.group.key == *key;
            let first = i == 0 || items[i - 1].group.key != item.group.key;
            let last = items
                .get(i + 1)
                .is_none_or(|next| next.group.key != item.group.key);
            if first && ours {
                band.0 = pieces.len();
                pieces.push((" ", DIM));
            }
            if i == index {
                here = pieces.len();
            } else if elsewhere.contains(&i) {
                open.push(pieces.len());
            }
            pieces.push((mark(item.state), light(item.state)));
            match (last, ours) {
                (false, _) => pieces.push((" ", DIM)),
                (true, true) => {
                    pieces.push((" ", DIM));
                    band.1 = pieces.len();
                    pieces.push(("  ", DIM));
                }
                (true, false) => pieces.push(("   ", DIM)),
            }
        }
        Lights {
            pieces,
            band,
            here,
            open,
        }
    }
}

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Good => [0x8f, 0xc0, 0x6f],
        // Not the red of "needs you": a failing check is news, not a question.
        Tone::Bad => [0xe0, 0x8a, 0x4a],
        Tone::Wait => [0xe7, 0xc5, 0x47],
        Tone::News => NEWS,
        Tone::Dim => DIM,
    }
}

/// The few words on the right of a tile's strip: the state, and what hooks added to it.
fn label(session: &dyn Tile, state: State) -> String {
    let label = match (state, session.note()) {
        (State::NeedsYou, Some(why)) => why,
        (State::Working, Some(tool)) => format!("working \u{b7} {tool}"),
        _ => word(state).to_string(),
    };
    // Its conversation was not started again: say where it is (#103).
    let label = match session.outside() {
        Some(pid) => format!("{label} \u{b7} agent runs outside remora, pid {pid}"),
        None => label,
    };
    let label = match session.cost() {
        Some(Some(n)) => format!("{label} \u{b7} {}", usd(n)),
        Some(None) => format!("{label} \u{b7} ?"),
        None => label,
    };
    match session.busy() {
        Some(cpu) => format!("{label} \u{b7} busy cpu {cpu}%"),
        None => label,
    }
}

/// What a title keeps on a narrow tile before the label gives way.
const TILE_TITLE_MIN: usize = 8;

/// The label as it fits a strip of `all` characters beside a title of `title`: its pieces
/// go from the end until the title has `TILE_TITLE_MIN`. When none fits, the light has to
/// say the state and the title stays; only why a terminal needs you beats its title.
fn tile_label(label: &str, title: usize, all: usize, need: bool) -> String {
    let want = title.min(TILE_TITLE_MIN) + 2;
    let mut parts: Vec<&str> = label.split(" \u{b7} ").collect();
    let first = parts[0];
    while !parts.is_empty() {
        let text = parts.join(" \u{b7} ");
        if text.chars().count() + want <= all {
            return text;
        }
        parts.pop();
    }
    match need {
        true => clip(first, all),
        false => String::new(),
    }
}

/// The sum of the agents' costs: "~$12.50", "~$12.50+" when one could not be read (the
/// sum is then a floor). None without an agent, and none when no cost could be read:
/// "~$0.00+" would look like a sum.
fn group_cost(costs: impl Iterator<Item = Option<Option<u64>>>) -> Option<String> {
    let costs: Vec<Option<u64>> = costs.flatten().collect();
    if costs.iter().all(Option::is_none) {
        return None;
    }
    let sum = usd(costs.iter().flatten().sum());
    Some(match costs.contains(&None) {
        true => format!("{sum}+"),
        false => sum,
    })
}

pub fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else if max_chars == 0 {
        String::new()
    } else {
        let mut s: String = text.chars().take(max_chars - 1).collect();
        s.push('…');
        s
    }
}

/// The same, cut in the middle, so that both ends stay: `widget.ne…staging some`.
pub fn clip_middle(text: &str, max_chars: usize) -> String {
    let n = text.chars().count();
    if n <= max_chars {
        return text.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    let tail = (max_chars - 1) / 2;
    let head = max_chars - 1 - tail;
    let chars: Vec<char> = text.chars().collect();
    let mut s: String = chars[..head].iter().collect();
    s.push('…');
    s.extend(&chars[n - tail..]);
    s
}

/// A team word in at most `max` characters: `title: staging some`, with the title cut in
/// the middle so that what changed stays whole. None when even that does not fit.
fn fit_word(word: &str, max: usize) -> Option<String> {
    if word.chars().count() <= max {
        return Some(word.to_string());
    }
    let (title, what) = word.rsplit_once(": ")?;
    let room = max.checked_sub(what.chars().count() + 2)?;
    (room >= WORD_TITLE_MIN).then(|| format!("{}: {what}", clip_middle(title, room)))
}

/// A word's title is cut down to this, and no further.
const WORD_TITLE_MIN: usize = 8;
/// The room a heading keeps for its first team word, before the branch and the whole
/// badge: what changed needs the user more than either.
const WORD_ROOM: usize = 32;
/// A pinned item's quiet word cuts its title to this, early: the marks stay whole, and
/// the full title is in focus (#132).
const QUIET_TITLE: usize = 16;
/// The band in focus shows this many pinned items, then `+N more`.
const BAND_MAX: usize = 3;

/// What a heading says for the team in `room` characters, left to right, each with
/// whether it is news: the words of news, then a quiet word for every other pinned item
/// (`widget.…-header ●◐○`), then `+N` for what did not fit, with ` ?` when one of those
/// is not known. A worktree with pins never shows less than that count.
pub fn team_words(words: &[String], pins: &[Pin], room: usize) -> Vec<(String, bool)> {
    let mut news_pins = pins.iter().filter(|p| p.news);
    let mut entries: Vec<(String, bool, Option<&Pin>)> = words
        .iter()
        .map(|w| (w.clone(), true, news_pins.next()))
        .collect();
    for p in pins.iter().filter(|p| !p.news) {
        let word = format!("{} {}", clip_middle(&p.title, QUIET_TITLE), p.marks());
        entries.push((word, false, Some(p)));
    }
    let count = |rest: &[(String, bool, Option<&Pin>)]| {
        let unknown = rest.iter().any(|(_, _, p)| p.is_some_and(|p| p.unknown()));
        let text = format!("+{}{}", rest.len(), if unknown { " ?" } else { "" });
        let news = rest.iter().any(|(_, news, _)| *news);
        (text, news)
    };
    let mut out = Vec::new();
    let mut left = room;
    for (k, (word, news, _)) in entries.iter().enumerate() {
        let rest = &entries[k + 1..];
        // Room for the count of what would come after, as long as anything does.
        let keep = match (pins.is_empty(), rest.is_empty()) {
            (false, false) => count(rest).0.chars().count() + 2,
            _ => 0,
        };
        let fitted = match news {
            true => fit_word(word, left.saturating_sub(keep)),
            false => (word.chars().count() <= left.saturating_sub(keep)).then(|| word.clone()),
        };
        let Some(word) = fitted else {
            if !pins.is_empty() {
                out.push(count(&entries[k..]));
            }
            return out;
        };
        left = left.saturating_sub(word.chars().count() + 2);
        out.push((word, *news));
    }
    out
}

/// The room a heading keeps for the team before the branch and the whole badge: its
/// first word (news, or else the first pinned item: the user pinned it), and the count
/// of the rest.
fn team_keep(words: &[String], pins: &[Pin]) -> usize {
    let first = match words.first() {
        Some(w) => w.chars().count().min(WORD_ROOM) + 2,
        None => pins.first().map_or(0, |p| {
            clip_middle(&p.title, QUIET_TITLE).chars().count() + p.marks().chars().count() + 3
        }),
    };
    let rest = pins.len().max(words.len()).saturating_sub(1);
    let count = match (pins.is_empty(), rest) {
        (true, _) | (_, 0) => 0,
        (false, n) => format!("+{n} ?").chars().count() + 2,
    };
    first + count
}

/// The pinned items the band in focus shows, news first and otherwise in the program's
/// order, and how many more there are. `held` counts as news too.
pub fn band_pins<'a>(
    pins: &'a [Pin],
    held: &std::collections::HashSet<String>,
) -> (Vec<&'a Pin>, usize) {
    let news = |p: &Pin| {
        p.news
            || p.cells
                .iter()
                .any(|c| c.news || held.contains(&format!("{}@{}", p.id, c.stage)))
    };
    let mut list: Vec<&Pin> = pins.iter().filter(|p| news(p)).collect();
    list.extend(pins.iter().filter(|p| !news(p)));
    let more = list.len().saturating_sub(BAND_MAX);
    list.truncate(BAND_MAX);
    (list, more)
}

/// One key of the bottom line: what to press and what it does there. When the line is
/// too short, the highest `rank` gives way first. A `chord` is pressed with Ctrl+Shift;
/// the line names that once, before the first chord.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub key: String,
    pub does: String,
    pub rank: u8,
    pub chord: bool,
}

fn hint(key: impl Into<String>, does: impl Into<String>, rank: u8) -> Hint {
    Hint {
        key: key.into(),
        does: does.into(),
        rank,
        chord: false,
    }
}

fn chord(key: impl Into<String>, does: impl Into<String>, rank: u8) -> Hint {
    Hint {
        chord: true,
        ..hint(key, does, rank)
    }
}

/// Where text from an input method goes (`Ui::ime_commit`).
#[derive(Debug, PartialEq)]
pub enum Typed {
    /// Into the open line; it is there already.
    Line,
    /// Into the terminal in focus, as this text.
    Terminal(String),
    /// Nowhere: the overview, a question on screen, or nothing to type.
    Nowhere,
}

/// The bottom line while the browser view takes dictation (#144). The system's own
/// dictation still has to be started: remora listens to nothing itself (decision 86).
pub const DICTATING: &str = "dictation: start your system's dictation and speak";

/// What the line names before the first chord.
const CHORD: &str = "ctrl+shift +";

/// The bottom line: a question or news first, if there is one, then the keys that work
/// right here, in the order they are shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Bottom {
    pub lead: String,
    /// True for a question or news: read, not skimmed.
    pub loud: bool,
    pub hints: Vec<Hint>,
}

/// How many characters the line takes: the lead, then each key and what it does, three
/// spaces apart, and the chord's name once before the first chord.
pub fn line_width(lead: &str, hints: &[Hint]) -> usize {
    let lead = lead.chars().count();
    let mut n = lead;
    let mut chorded = false;
    for (k, h) in hints.iter().enumerate() {
        if k > 0 || lead > 0 {
            n += 3;
        }
        if h.chord && !chorded {
            n += CHORD.chars().count() + 2;
            chorded = true;
        }
        n += h.key.chars().count();
        if !h.does.is_empty() {
            n += 1 + h.does.chars().count();
        }
    }
    n
}

/// The rank of the keys the load chart's bars may take the place of: the ones least
/// needed, which `?` lists anyway.
pub const CHART_OUTRANKS: u8 = 4;

/// The keys of the bottom line and what of the load chart fits after them in `room`: its
/// label and bars, its bars alone, or nothing. The bars take the place of keys of rank
/// `CHART_OUTRANKS` only; the label never takes a key's place. Three characters apart.
pub fn line_and_chart(
    lead: &str,
    hints: &[Hint],
    room: usize,
    label: usize,
    bars: usize,
) -> (Vec<Hint>, bool, bool) {
    let after = |kept: &[Hint]| {
        let free = room.saturating_sub(line_width(lead, kept) + 3);
        (free >= bars + 1 + label, free >= bars)
    };
    let all = fit_hints(lead, hints, room);
    if let (label, true) = after(&all) {
        return (all, label, true);
    }
    let fewer = fit_hints(lead, hints, room.saturating_sub(bars + 3));
    let lost = all.iter().filter(|h| !fewer.contains(h));
    if lost.clone().all(|h| h.rank >= CHART_OUTRANKS) {
        let (label, bars) = after(&fewer);
        return (fewer, label, bars);
    }
    (all, false, false)
}

/// The keys that fit in `room` characters after the lead, in their order: whole keys
/// give way, highest rank first and the last of equal rank first, never a key cut short.
pub fn fit_hints(lead: &str, hints: &[Hint], room: usize) -> Vec<Hint> {
    let mut kept: Vec<Hint> = hints.to_vec();
    while !kept.is_empty() && line_width(lead, &kept) > room {
        let worst = kept
            .iter()
            .enumerate()
            .max_by_key(|(k, h)| (h.rank, *k))
            .map(|(k, _)| k)
            .unwrap_or(0);
        kept.remove(worst);
    }
    kept
}

/// "next waiting", and how many wait besides the tile at `c`.
fn next_waiting(items: &[Item], c: usize) -> String {
    let waiting = items
        .iter()
        .enumerate()
        .filter(|(i, it)| *i != c && it.state == State::NeedsYou)
        .count();
    match waiting {
        0 => "next waiting".to_string(),
        n => format!("next waiting \u{b7} {n}"),
    }
}

/// How many worktrees the board shows.
fn worktrees(items: &[Item]) -> usize {
    (0..items.len())
        .filter(|i| *i == 0 || items[*i].group.key != items[i - 1].group.key)
        .count()
}

/// How many terminals run in the worktree of the tile at `c`, that one included.
fn terminals_beside(items: &[Item], c: usize) -> usize {
    let Some(here) = items.get(c) else {
        return 0;
    };
    items
        .iter()
        .filter(|i| i.group.key == here.group.key && i.state != State::Dormant)
        .count()
}

/// Where a step along its worktree takes the terminal at `c`: the place among the
/// worktree's terminals so many on, if there is one. Tiles without a terminal stay.
fn moved(items: &[Item], c: usize, step: i32) -> Option<usize> {
    let here = items.get(c).filter(|i| i.state != State::Dormant)?;
    let run: Vec<usize> = (0..items.len())
        .filter(|i| items[*i].group.key == here.group.key && items[*i].state != State::Dormant)
        .collect();
    let at = run.iter().position(|i| *i == c)? as i32 + step;
    let to = *run.get(usize::try_from(at).ok()?)?;
    (to != c).then_some(to)
}

/// Whether the band of the worktree of the tile at `c` can move a place toward `step`.
fn band_moves(items: &[Item], c: usize, step: i32) -> bool {
    items.get(c).is_some_and(|here| {
        crate::board::band_moved(&crate::board::bands(items), &here.group.key, step).is_some()
    })
}

/// The keys of an open line: every other key is text.
fn line_keys(input: &Input, model: &str, plan: Option<&crate::board::RemovalView>) -> Vec<Hint> {
    let paste = hint("ctrl+v", "paste", 2);
    let cancel = hint("esc", "cancel", 0);
    if input.find {
        return vec![
            hint("up/down", "pick", 1),
            hint("enter", "go there", 0),
            cancel,
            paste,
        ];
    }
    if input.parent {
        return vec![
            hint("up/down", "pick", 0),
            hint("enter", "choose", 0),
            cancel,
        ];
    }
    if input.worktrees {
        return vec![
            hint("up/down", "choose", 0),
            hint("enter", "plan to remove it", 0),
            hint("shift+tab", "one folder", 1),
            hint("esc", "close", 0),
        ];
    }
    // Removing takes the typed word and Enter; Escape keeps the worktree.
    if input.remove {
        return match plan {
            Some(p) if p.removing => vec![hint(
                "esc",
                "close this: what git did is said when it is done",
                0,
            )],
            Some(p) if p.ready => vec![
                hint("enter", "remove it, with the word", 0),
                hint("esc", "keep it", 0),
            ],
            _ => vec![hint("esc", "close", 0)],
        };
    }
    if input.launch {
        return vec![
            hint("ctrl+v", "paste a link", 0),
            hint("up/down", "pick a launcher", 1),
            hint("enter", "start", 0),
            cancel,
        ];
    }
    let enter = match input.agent {
        true => "start it",
        false => "make it",
    };
    let mut keys = vec![
        hint("enter", enter, 0),
        hint("tab", format!("model: {model}"), 1),
    ];
    // A new worktree also picks where it comes off from.
    if !input.agent {
        keys.push(hint("shift+tab", format!("from: {}", input.base.name()), 1));
    }
    keys.extend([cancel, paste]);
    keys
}

pub struct Ui {
    pub mode: Mode,
    /// True while the list of all keys is open (`?`): any key closes it.
    pub keys: bool,
    /// In focus, the worktree's terminals side by side (`s`, `ctrl+shift+s`). A choice of the
    /// moment: not saved, and it follows the selected terminal's worktree.
    pub beside: bool,
    /// Index of the selected session: the tile with the bright border, or the one in focus.
    pub cursor: usize,
    /// Display scale of the window (1.0 on a plain screen, 2.0 on a high-density one).
    pub scale: f32,
    /// The user's text zoom.
    pub zoom: f32,
    /// True while the overview asks whether to close the selected session.
    pub confirm_close: bool,
    /// True after `k`: the next key is the number for the selected terminal (#185).
    pub numbering: bool,
    /// Where the last frame drew the row of numbered terminals (#185): its top, and the
    /// width of a character there. A click lays the row out again from the list as it is.
    pub(crate) row_at: Option<(f32, f32)>,
    /// The question while the overview asks whether to quit with agents in a turn.
    pub confirm_quit: Option<String>,
    /// What the header says about a newer remora: "update: 3 new commits".
    pub update: Option<String>,
    /// What the team programs say: header lines and words on worktree headings.
    pub team: crate::board::TeamView,
    /// remora's own load, for the small chart at the end of the bottom line.
    pub meter: Option<crate::board::Meter>,
    /// Whether that chart shows (`m`).
    pub meter_on: bool,
    /// The worktrees of the repository that are not on the board, for find.
    pub others: Vec<Other>,
    /// The user's launchers, for `l`.
    pub launchers: Vec<Launcher>,
    /// What `default` means, by group key, as the host found it when a picker opened
    /// (#145). A worktree not in it shows `default` alone.
    pub default_models: crate::board::Defaults,
    /// Something the user should read once, shown where the key hints are.
    pub message: Option<String>,
    /// How the key that zooms in and out is called here; a browser needs another one.
    pub toggle_key: &'static str,
    /// The window with a browser view to open: the footer names `Ctrl+Shift+O`.
    pub browser_key: bool,
    /// Text marked in the terminal in focus.
    pub selection: Option<Span>,
    /// What an input method is still putting together (dictation while you speak, or a
    /// word being composed): drawn at the cursor of the terminal in focus, not yet sent.
    pub preedit: Option<String>,
    /// True while the browser view takes dictation (#144): its hidden field has the keys,
    /// and the bottom line says so.
    pub dictating: bool,
    /// Stages that were news when the user came into focus on this worktree: they keep
    /// the colour for news in the band until the user leaves, though looking has made
    /// them seen (#132). `program/item@stage`.
    held: (Option<String>, std::collections::HashSet<String>),
    /// Where the terminal in focus was last drawn: corner, cell size, rows and columns.
    term: std::cell::Cell<Option<Drawn>>,
    /// The line being typed into, while it is open.
    pub input: Option<Input>,
    /// What the user entered for a new worktree, until its owner takes it.
    pub submitted: Option<String>,
    /// The model chosen with it; None for Claude Code's own default.
    pub submitted_model: Option<&'static str>,
    /// For a new worktree: where it comes off from.
    pub submitted_base: Base,
    /// What the user picked for a worktree to stand under, until its owner takes it.
    pub chosen_parent: Option<Parent>,
    /// The model chosen last time, offered first next time (0: the default).
    last_model: usize,
    anim: Option<(f32, u64)>,
    /// How many views the window is split into (`d`); the browser view has one.
    pub views: usize,
    /// Whether this view takes the keys. With one view it always does.
    pub keys_here: bool,
    /// The terminals another view of the window has open: this one never opens them too,
    /// not even beside another (indexes of the board, as `shown` counts them).
    pub taken: Vec<usize>,
    /// Every terminal another view of the window has open, for the marks under the lights.
    pub elsewhere: Vec<usize>,
    /// The plan to remove a worktree, while it is open (#170). Only the window has one.
    pub removal: Option<crate::board::RemovalView>,
    /// The first line of that plan the box shows: a long plan scrolls (up/down, the
    /// wheel, page up/down), and the box says how many lines are above and below.
    pub removal_top: usize,
    /// How many plan lines the box had room for when last drawn: a page, and how far
    /// down it goes.
    removal_room: std::cell::Cell<usize>,
    /// The list of worktrees that could go, while it is open (#170 step 2). Only the
    /// window has one.
    pub worktrees: Option<crate::board::WorktreesView>,
    /// The row chosen in it, by its path: rows move as sizes are read.
    pub worktrees_pick: Option<String>,
    /// The folder it is narrowed to, by its name: folders join the list as it is read.
    pub worktrees_folder: Option<String>,
    /// The first row the box shows.
    worktrees_top: std::cell::Cell<usize>,
    /// The browser view without a live connection to remora (#163): the board is hidden,
    /// since its lights may no longer hold, and this says why.
    pub offline: Option<&'static str>,
}

impl Ui {
    pub fn new(mode: Mode, scale: f32) -> Ui {
        Ui {
            mode,
            keys: false,
            cursor: 0,
            scale,
            zoom: 1.0,
            confirm_close: false,
            numbering: false,
            row_at: None,
            confirm_quit: None,
            update: None,
            team: Default::default(),
            meter: None,
            meter_on: true,
            others: Vec::new(),
            launchers: Vec::new(),
            default_models: crate::board::Defaults::new(),
            message: None,
            toggle_key: "ctrl+tab",
            browser_key: false,
            selection: None,
            preedit: None,
            dictating: false,
            held: (None, std::collections::HashSet::new()),
            term: std::cell::Cell::new(None),
            input: None,
            submitted: None,
            submitted_model: None,
            submitted_base: Base::Here,
            chosen_parent: None,
            last_model: 0,
            anim: None,
            beside: false,
            views: 1,
            keys_here: true,
            taken: Vec::new(),
            elsewhere: Vec::new(),
            offline: None,
            removal: None,
            removal_top: 0,
            removal_room: std::cell::Cell::new(10),
            worktrees: None,
            worktrees_pick: None,
            worktrees_folder: None,
            worktrees_top: std::cell::Cell::new(0),
        }
    }

    /// Another view of the same board, for a split window: on the board, on the tile
    /// this one has selected, and dressed as this one is (size, keys, what the header
    /// knows).
    pub fn fresh_view(&self) -> Ui {
        let mut ui = Ui::new(Mode::Overview, self.scale);
        ui.cursor = self.cursor;
        ui.zoom = self.zoom;
        ui.toggle_key = self.toggle_key;
        ui.browser_key = self.browser_key;
        ui.meter_on = self.meter_on;
        ui.meter = self.meter.clone();
        ui.update = self.update.clone();
        ui.team = self.team.clone();
        ui.others = self.others.clone();
        ui.launchers = self.launchers.clone();
        ui.default_models = self.default_models.clone();
        ui.last_model = self.last_model;
        ui
    }

    /// `default`, with what it means in the worktree `key` (or, with `new`, in a new
    /// worktree off it) when the host found that out: `default (opus)`,
    /// `default (last: sonnet)` (#145).
    fn default_label(&self, key: Option<&str>, new: bool) -> String {
        match self.default_models.get(key.unwrap_or("")) {
            Some([here, off]) => format!("default ({})", if new { off } else { here }),
            None => "default".into(),
        }
    }

    /// The model a new worktree or agent starts with, as shown: one picked by name, or
    /// `default` as it is where the agent starts: the selected worktree, or for `w` a new
    /// worktree off it.
    fn model_label(&self, input: &Input, items: &[Item]) -> String {
        let new = !input.agent && !input.launch;
        match input.model_name() {
            Some(m) => m.to_string(),
            None => self.default_label(here(items, self.cursor), new),
        }
    }

    /// Goes to the board or into the selected terminal at once, without the zoom: for a
    /// view that is put back where it was.
    pub fn put(&mut self, mode: Mode) {
        self.mode = mode;
        self.anim = None;
        self.selection = None;
        self.confirm_close = false;
        self.numbering = false;
    }

    /// The terminals this view has open: the one in focus, or the columns side by side.
    /// None on the board.
    pub fn in_focus(&self, items: &[Item]) -> Vec<usize> {
        let open = self.mode == Mode::Focus
            && items
                .get(self.cursor)
                .is_some_and(|i| i.state != State::Dormant);
        match open {
            true => self.shown(items),
            false => Vec::new(),
        }
    }

    fn target(&self) -> f32 {
        if self.mode == Mode::Focus {
            1.0
        } else {
            0.0
        }
    }

    /// 0.0 is the overview, 1.0 is focus, between is the zoom on its way.
    fn z(&self, now: u64) -> f32 {
        match self.anim {
            Some((from, start)) => {
                let t = (now.saturating_sub(start) as f32 / ZOOM_MS).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                from + (self.target() - from) * eased
            }
            None => self.target(),
        }
    }

    /// A question that takes the next key: in a terminal too, that key answers it and
    /// never reaches the program.
    pub fn asking(&self) -> bool {
        self.confirm_close || self.numbering || self.confirm_quit.is_some()
    }

    pub fn animating(&self, now: u64) -> bool {
        self.anim
            .is_some_and(|(_, start)| (now.saturating_sub(start) as f32) < ZOOM_MS)
    }

    pub fn set_mode(&mut self, mode: Mode, now: u64) {
        self.selection = None;
        if mode != self.mode {
            self.anim = Some((self.z(now), now));
            self.mode = mode;
            self.confirm_close = false;
            self.numbering = false;
        }
    }

    fn base_px(&self) -> f32 {
        (BASE_PX * self.scale * self.zoom).round()
    }

    fn label_px(&self) -> f32 {
        (12.0 * self.scale).round()
    }

    /// Whether a tile whose miniature would be `px` large shows the terminal's last lines
    /// instead: the columns and lines of text with cells like `m` that fit into `w` x `h`.
    fn last_lines(&self, m: &Metrics, px: f32, w: f32, h: f32) -> Option<(usize, usize)> {
        let (across, down) = ((w / m.cw).max(0.0) as usize, (h / m.ch).max(0.0) as usize);
        (px < READABLE_PX * self.scale && across >= READABLE_GRID.0 && down >= READABLE_GRID.1)
            .then_some((across, down))
    }

    /// What a card shows of its terminal in `area`: `unit` is the terminal font's cell at
    /// 100 px, `label` at the size of a title. `may_tail` when the last lines would do (a
    /// tile whose program does not lay out its whole screen).
    fn body(
        &self,
        unit: Metrics,
        label: Metrics,
        (cols, rows): (u16, u16),
        (aw, ah): (f32, f32),
        max_px: f32,
        may_tail: bool,
    ) -> Body {
        let px = fit_px(unit, cols, rows, aw, ah, max_px);
        match self.last_lines(&label, px, aw, ah).filter(|_| may_tail) {
            Some((across, down)) => Body::Lines(across, down),
            None if px >= MINIATURE_PX => Body::Miniature(px),
            None => Body::Nothing,
        }
    }

    /// Space between a card's edge and its terminal.
    fn inset(&self) -> f32 {
        (5.0 * self.scale).round()
    }

    fn strip_h(&self, r: &Renderer) -> f32 {
        (r.metrics(self.label_px()).ch * 1.5).round()
    }

    /// The terminals in focus: the selected one, or with `beside` its worktree's
    /// terminals (dormant tiles aside), at most `BESIDE_MAX`, the selected one among them.
    pub fn shown(&self, items: &[Item]) -> Vec<usize> {
        let c = self.cursor;
        if !self.beside || self.mode != Mode::Focus || c >= items.len() {
            return vec![c];
        }
        let key = &items[c].group.key;
        let all: Vec<usize> = (0..items.len())
            // The selected one stays even when dormant: a click looks it up in this list.
            .filter(|i| {
                *i == c
                    || (items[*i].group.key == *key
                        && items[*i].state != State::Dormant
                        && !self.taken.contains(i))
            })
            .collect();
        if all.len() <= BESIDE_MAX {
            return all;
        }
        let at = all.iter().position(|i| *i == c).unwrap_or(0);
        let from = at.saturating_sub(1).min(all.len() - BESIDE_MAX);
        all[from..from + BESIDE_MAX].to_vec()
    }

    /// The window cut into `n` columns for the terminals side by side.
    pub fn columns(&self, w: f32, h: f32, n: usize) -> Vec<Rect> {
        let n = n.max(1);
        let gap = (6.0 * self.scale).round();
        let cw = ((w - gap * (n - 1) as f32) / n as f32).floor();
        (0..n)
            .map(|k| Rect {
                x: k as f32 * (cw + gap),
                y: 0.0,
                w: cw,
                h,
            })
            .collect()
    }

    /// The height of the bottom line in focus; the terminals get the rest of the window.
    pub fn foot_h(&self) -> f32 {
        (28.0 * self.scale).round()
    }

    /// The lines of the band in focus for the worktree with this group key: one per
    /// pinned item shown, and one for `+N more`.
    pub fn band_rows(&self, key: &str) -> usize {
        let n = self.team.pins_of(key).len();
        n.min(BAND_MAX) + usize::from(n > BAND_MAX)
    }

    fn band_line(&self) -> f32 {
        (self.label_px() * 1.6).round()
    }

    /// The height of the row of numbered terminals at the top (#185): on the board under
    /// the header, in focus over the terminal. None while no number is given.
    pub fn row_h(&self, items: &[Item]) -> f32 {
        match given(items) {
            true => (self.label_px() * 2.0).round(),
            false => 0.0,
        }
    }

    /// The height of the band over the terminals in focus; none without pins.
    pub fn band_h(&self, key: &str) -> f32 {
        match self.band_rows(key) {
            0 => 0.0,
            n => n as f32 * self.band_line() + (8.0 * self.scale).round(),
        }
    }

    /// Keeps the news of the worktree in focus (none on the board) for the band, from
    /// the view the user saw on coming in: looking makes it seen at once.
    pub fn hold_news(&mut self, key: Option<&str>) {
        if self.held.0.as_deref() != key {
            self.held = (key.map(str::to_string), Default::default());
        }
        let Some(key) = key else { return };
        for p in self.team.pins_of(key) {
            for c in p.cells.iter().filter(|c| c.news) {
                self.held.1.insert(format!("{}@{}", p.id, c.stage));
            }
        }
    }

    /// The group key of the worktree in focus, if this view is in focus.
    pub fn focus_key(&self, items: &[Item]) -> Option<String> {
        let item = items
            .get(self.cursor)
            .filter(|_| self.mode == Mode::Focus)?;
        Some(item.group.key.clone())
    }

    /// The grid of each session: its column's when it stands beside others in focus, the
    /// whole window's otherwise, less the bottom line either way.
    pub fn grids(&self, r: &Renderer, w: f32, h: f32, items: &[Item]) -> Vec<(u16, u16)> {
        // Less the band of its worktree's pinned items, where it has any, and the row of
        // numbered terminals.
        let row = self.row_h(items);
        let mut grids: Vec<(u16, u16)> = items
            .iter()
            .map(|i| self.grid(r, w, h - row - self.band_h(&i.group.key)))
            .collect();
        let shown = self.shown(items);
        if shown.len() > 1 {
            let band = self.band_h(&items[shown[0]].group.key);
            let stage = h - self.foot_h() - band - row;
            for (k, col) in self.columns(w, stage, shown.len()).iter().enumerate() {
                grids[shown[k]] = self.card_grid(r, col.w, col.h);
            }
        }
        grids
    }

    /// The grid a session gets when it is in focus in a window of this size.
    pub fn grid(&self, r: &Renderer, w: f32, h: f32) -> (u16, u16) {
        self.card_grid(r, w, h - self.foot_h())
    }

    /// The grid of a card this size in focus: less its strip and inset.
    fn card_grid(&self, r: &Renderer, w: f32, h: f32) -> (u16, u16) {
        let inset = self.inset();
        r.grid_for(
            self.base_px(),
            w - 2.0 * inset,
            h - self.strip_h(r) - 2.0 * inset,
        )
    }

    /// Where everything in the overview goes. Each worktree is a block: a heading with its
    /// terminals below, the first one larger than the rest (`Block`). Blocks follow each
    /// other like words on a page, as large as fits; a worktree without a terminal is its
    /// heading alone.
    fn plan(&self, items: &[Item], w: f32, h: f32) -> Plan {
        let s = self.scale;
        let (margin, gap, bottom) = (18.0 * s, 12.0 * s, 36.0 * s);
        // Under the row of numbered terminals, a little air before the first heading.
        let row = self.row_h(items);
        let top = HEADER_H * s + row + if row > 0.0 { (6.0 * s).round() } else { 0.0 };
        let (head_h, apart, below) = ((26.0 * s).round(), 28.0 * s, 10.0 * s);
        let (aw, ah) = ((w - 2.0 * margin).max(1.0), (h - top - bottom).max(1.0));
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            match runs.last_mut() {
                Some((first, len)) if items[*first].group.key == item.group.key => *len += 1,
                _ => runs.push((i, 1)),
            }
        }
        // Families: a worktree at the top and everything after it that stands deeper.
        let mut family = Vec::with_capacity(runs.len());
        for (k, run) in runs.iter().enumerate() {
            let top = k == 0 || items[run.0].group.depth == 0;
            family.push(if top { k } else { family[k - 1] });
        }
        let has_children = |f: usize| {
            runs.iter()
                .enumerate()
                .any(|(k, r)| family[k] == f && items[r.0].group.depth > 0)
        };
        let band_pad = (6.0 * s).round();
        let tiles_in = |&(first, len): &(usize, usize)| {
            let bare = items[first..first + len]
                .iter()
                .all(|i| i.state == State::Dormant);
            if bare {
                0
            } else {
                len
            }
        };
        // Lays the blocks out for small tiles of one width; returns the height it takes.
        let lay = |tw: f32, place: &mut dyn FnMut(usize, Rect, f32, Block)| -> f32 {
            let th = (tw * h / w).floor();
            let per_line = (((aw + gap) / (tw + gap)).floor() as usize).max(LEAD);
            let (mut x, mut y, mut line_h) = (0.0f32, 0.0f32, 0.0f32);
            for (number, run) in runs.iter().enumerate() {
                let count = tiles_in(run);
                let shape = Block::new(count, per_line);
                let (bw, bh) = match count {
                    0 => {
                        // As wide as its line of text, roughly.
                        let group = &items[run.0].group;
                        let chars = group.name.chars().count()
                            + group.branch.as_ref().map_or(0, |b| b.chars().count() + 2);
                        (((chars + 22) as f32 * 8.0 * s).min(aw), head_h)
                    }
                    _ => {
                        let rows = (LEAD + shape.below) as f32;
                        let bw = shape.across as f32 * (tw + gap) - gap;
                        (bw, head_h + rows * (th + gap) - gap)
                    }
                };
                // A family with children keeps its lines to itself.
                let starts = family[number] == number;
                let apart_family = starts
                    && number > 0
                    && (has_children(number) || has_children(family[number - 1]));
                if x > 0.0 && (x + bw > aw + 0.5 || apart_family) {
                    x = 0.0;
                    y += line_h + below;
                    if apart_family {
                        y += 2.0 * band_pad;
                    }
                    line_h = 0.0;
                }
                let block = Rect {
                    x: (margin + x).round(),
                    y: (top + y).round(),
                    w: bw,
                    h: bh,
                };
                place(number, block, th, shape);
                x += bw + apart;
                line_h = line_h.max(bh);
            }
            y + line_h
        };
        // The widest tiles with which everything is in sight.
        let total: usize = runs.iter().map(tiles_in).sum();
        // Height only grows with the width, so halve the range. Trying only `aw / across`
        // misses the space between blocks and can leave a whole column empty.
        // The bounds are the lead's, as they were every tile's: at most half the window,
        // at least 40 wide.
        let small = |lead: f32| (lead - gap * (LEAD - 1) as f32) / LEAD as f32;
        let min = small(40.0 * s + gap);
        let (mut lo, mut hi) = (min, small((w * 0.5).min(aw)).max(min));
        if total == 0 || lay(hi, &mut |_, _, _, _| {}) <= ah {
            lo = hi;
        }
        while hi - lo > 0.5 {
            let mid = (lo + hi) * 0.5;
            if lay(mid, &mut |_, _, _, _| {}) <= ah {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let tw = lo.floor().max(min.floor());
        let nowhere = Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
        let mut rects = vec![nowhere; items.len()];
        let mut heads = Vec::new();
        lay(tw, &mut |number, block, th, shape| {
            let (first, len) = runs[number];
            let head = Rect { h: head_h, ..block };
            heads.push((first, len, head));
            if tiles_in(&runs[number]) == 0 {
                for rect in &mut rects[first..first + len] {
                    *rect = head;
                }
                return;
            }
            for k in 0..len {
                let (col, row, span) = shape.cell(k);
                let span = span as f32;
                rects[first + k] = Rect {
                    x: (block.x + col as f32 * (tw + gap)).round(),
                    y: (block.y + head_h + row as f32 * (th + gap)).round(),
                    w: span * (tw + gap) - gap,
                    h: span * (th + gap) - gap,
                };
            }
        });
        // One band behind each family with children, around all its blocks.
        let mut bands = Vec::new();
        for f in (0..runs.len()).filter(|f| family[*f] == *f && has_children(*f)) {
            let parts = (0..runs.len()).filter(|k| family[*k] == f).flat_map(|k| {
                let (first, len) = runs[k];
                let head = heads[k].2;
                std::iter::once(head).chain(rects[first..first + len].iter().copied())
            });
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for r in parts {
                x0 = x0.min(r.x);
                y0 = y0.min(r.y);
                x1 = x1.max(r.x + r.w);
                y1 = y1.max(r.y + r.h);
            }
            bands.push(Rect {
                x: x0 - band_pad,
                y: y0 - band_pad,
                w: x1 - x0 + 2.0 * band_pad,
                h: y1 - y0 + 2.0 * band_pad,
            });
        }
        Plan {
            rects,
            heads,
            bands,
        }
    }

    /// The tile under a point of the overview.
    pub fn tile_at(&self, items: &[Item], w: f32, h: f32, x: f32, y: f32) -> Option<usize> {
        let rects = self.plan(items, w, h).rects;
        rects.iter().position(|t| t.contains(x, y))
    }

    /// The heading of one worktree: the most pressing light of its terminals, its name,
    /// branch and pull request, and the number that jumps to it.
    #[allow(clippy::too_many_arguments)]
    fn heading<T: Tile>(
        &self,
        r: &mut Renderer,
        number: usize,
        counted: bool,
        head: Rect,
        tiles: &[T],
        selected: bool,
        parent: Option<&str>,
    ) {
        let s = self.scale;
        let px = (13.0 * s).round();
        let m = r.metrics(px);
        let group = tiles[0].group();
        let state = URGENCY
            .into_iter()
            .find(|want| tiles.iter().any(|t| t.state() == *want))
            .unwrap_or(State::Idle);
        let bare = state == State::Dormant;
        if bare && selected {
            let b = (2.0 * s).round();
            r.rect(
                head.x - b,
                head.y - b,
                head.w + 2.0 * b,
                head.h + 2.0 * b,
                SELECTED,
                1.0,
            );
            r.rect(head.x, head.y, head.w, head.h, STRIP, 1.0);
        }
        let y = head.y + ((head.h - m.ch) / 2.0).round();
        let pad = (8.0 * s).round();
        // The worktree's hue, as at the left edge of each of its terminals.
        let edge = (4.0 * s).round();
        let bar = (m.ch + 2.0 * s).round();
        let hue = worktree_hue(number - 1);
        r.rect(
            head.x,
            head.y + ((head.h - bar) / 2.0).round(),
            edge,
            bar,
            hue,
            1.0,
        );
        let mut x = head.x + pad;
        if counted && number <= 9 {
            x += r.text(x, y, px, DIM, &number.to_string()) + m.cw;
        }
        x += r.text(x, y, px, light(state), mark(state)) + m.cw;
        // What fits, in this order: the name; the pull request's most pressing word (it
        // says whether the work needs you); the parent, down to a stub; the branch; then
        // the whole pull request badge in place of its short form.
        let room = ((head.x + head.w - pad - x) / m.cw).max(0.0) as usize;
        let branch = group.branch.clone().filter(|b| *b != group.name);
        let (badge, short) = (tiles[0].badge(), tiles[0].short_badge());
        let len = |b: &Option<Badge>| b.as_ref().map_or(0, |b| b.text.chars().count() + 2);
        // The name gives way down to a stub one still knows it by, for the short badge.
        let name_len = group.name.chars().count().min(NAME_STUB) + 2;
        // Narrower still: the number alone, in the badge's colour.
        let number = short.as_ref().map(|b| Badge {
            text: b.text.split(' ').next().unwrap_or("").to_string(),
            tone: b.tone,
        });
        let fits = |b: &Option<Badge>| name_len + len(b) <= room + 2;
        let short = [short, number].into_iter().find(fits).flatten();
        let room = room.saturating_sub(len(&short));
        let words = self.team.words_of(&group.key);
        let pins = self.team.pins_of(&group.key);
        // Never so much that the name goes below the stub one knows it by.
        let keep = team_keep(words, pins).min(room.saturating_sub(name_len));
        let room = room.saturating_sub(keep);
        let branch_len = branch.as_ref().map_or(0, |b| b.chars().count() + 2);
        let (parent, name, _) = heading_fit(room, &group.name, parent, branch_len);
        let mut left = room;
        if let Some(parent) = parent {
            x += r.text(x, y, px, DIM, &format!("{parent} \u{203a} "));
            left = left.saturating_sub(parent.chars().count() + 3);
        }
        let name_color = if bare { DIM } else { TEXT };
        let mut used = name.chars().count() + 2;
        let _ = selected;
        x += r.text(x, y, px, name_color, &name) + m.cw * 2.0;
        // A worktree being made says so, and that it is alive, before anything else.
        if let Some((step, ms)) = tiles[0].making() {
            let words = making_words(&step, ms);
            let words = clip(&words, left.saturating_sub(used));
            x += r.text(x, y, px, DIM, &words) + m.cw * 2.0;
            used += words.chars().count() + 2;
        }
        if let Some(branch) = branch.filter(|_| used + branch_len <= left) {
            used += branch_len;
            x += r.text(x, y, px, DIM, &branch) + m.cw * 2.0;
        }
        // The whole badge where it fits in what is left, else its short form.
        let left = left + len(&short);
        let whole = badge.filter(|b| used + b.text.chars().count() <= left);
        if let Some(badge) = whole.or(short) {
            x += r.text(x, y, px, tone(badge.tone), &badge.text) + m.cw * 2.0;
        }
        // At the right end, what its agents cost together, where that fits.
        let sum = group_cost(tiles.iter().map(|t| t.cost()));
        let mut end = head.x + head.w - pad;
        if let Some(sum) = sum {
            let w = r.text_width(px, sum.chars().count());
            if end - w >= x {
                r.text(end - w, y, px, DIM, &sum);
                end -= w + m.cw * 2.0;
            }
        }
        // What the team programs say about it: news, never a light, then each other
        // pinned item quietly. The title gives way in the middle; what changed and the
        // marks stay whole.
        let room = ((end - x) / m.cw).max(0.0) as usize;
        for (word, news) in team_words(words, pins, room) {
            let color = if news { NEWS } else { DIM };
            x += r.text(x, y, px, color, &word) + m.cw * 2.0;
        }
    }

    /// The plan to remove a worktree, over whatever is shown, with the line for the word
    /// under it (#170): what goes, what stays, and what is against it in the colour of
    /// what needs you.
    fn removal_box(&self, r: &mut Renderer, input: &Input, list: &[Item]) {
        let (w, h) = r.size();
        let s = self.scale;
        let px = (14.0 * s).round();
        let m = r.metrics(px);
        let pad = (12.0 * s).round();
        let view = self.removal.as_ref();
        // The tile's name on the board; a worktree from the list may have none there.
        let name = match view {
            Some(v) => list
                .iter()
                .find(|i| i.group.key == v.key)
                .map_or(v.name.clone(), |i| i.group.name.clone()),
            None => list
                .get(self.cursor)
                .map_or(String::new(), |i| i.group.name.clone()),
        };
        let plan: &[(String, bool)] = view.map_or(&[], |v| &v.lines);
        let busy = view.and_then(|v| v.busy.clone());
        let ready = view.is_some_and(|v| v.ready);
        let row = m.ch + pad * 0.5;
        let by = (h * 0.12).round();
        // Rows for the plan below the word's row. A longer plan scrolls, and a row above
        // and one below it say how much is out of sight: every name can be read.
        let rows = (((h - by - 2.0 * pad) / row).floor() as usize)
            .saturating_sub(3)
            .max(3);
        let scrolls = plan.len() > rows;
        let room = if scrolls { rows - 2 } else { rows };
        self.removal_room.set(room);
        let top = self.removal_top.min(plan.len().saturating_sub(room));
        let end = (top + room).min(plan.len());
        let body = end - top + 2 * usize::from(scrolls);
        let bw = (m.cw * 96.0 + 2.0 * pad).min(w - 4.0 * pad);
        let bx = ((w - bw) / 2.0).round();
        let bh = row * (body + 1) as f32 + 1.5 * pad;
        let b = (2.0 * s).round();
        r.rect(bx - b, by - b, bw + 2.0 * b, bh + 2.0 * b, SELECTED, 1.0);
        r.rect(bx, by, bw, bh, STRIP, 1.0);
        let cols = ((bw - 2.0 * pad) / m.cw).max(1.0) as usize;
        let mut y = by + pad;
        let mut x = bx + pad;
        x += r.text(x, y, px, DIM, &format!("remove {}  ", clip(&name, 40)));
        match &busy {
            Some((step, ms)) => {
                r.text(x, y, px, DIM, &making_words(step, *ms));
            }
            None => {
                let left = ((bx + bw - pad - x) / m.cw).max(1.0) as usize;
                let typed = clip(&input.text, left.saturating_sub(1));
                x += r.text(x, y, px, TEXT, &typed);
                r.rect(x, y, (2.0 * s).round(), m.ch, TEXT, 1.0);
                if input.text.is_empty() {
                    let hint = match ready {
                        true => "type remove, then enter",
                        false => "nothing to type: it cannot go now",
                    };
                    r.text(x + m.cw, y, px, DIM, hint);
                }
            }
        }
        y += row;
        if scrolls {
            if top > 0 {
                r.text(bx + pad, y, px, DIM, &format!("{top} more lines above"));
            }
            y += row;
        }
        for (i, (text, against)) in plan[top..end].iter().enumerate() {
            // The folder first and plain; what is against it stands out.
            let color = match (*against, top + i) {
                (true, _) => NEED,
                (_, 0) => TEXT,
                _ => DIM,
            };
            r.text(bx + pad, y, px, color, &clip(text, cols));
            y += row;
        }
        let below = plan.len() - end;
        if scrolls && below > 0 {
            let said = format!("{below} more lines below: up/down, page up/down or the wheel");
            r.text(bx + pad, y, px, DIM, &said);
        }
    }

    /// Moves the plan to remove a worktree `by` lines (down when positive), as far as
    /// there is more to show.
    fn scroll_removal(&mut self, by: i32) {
        let len = self.removal.as_ref().map_or(0, |v| v.lines.len());
        let last = len.saturating_sub(self.removal_room.get().max(1));
        let top = (self.removal_top as i64 + i64::from(by)).clamp(0, last as i64);
        self.removal_top = top as usize;
    }

    /// The folders the list's worktrees live under, each once, in order.
    pub fn worktree_folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = self
            .worktrees
            .iter()
            .flat_map(|v| v.rows.iter().map(|r| r.under.clone()))
            .collect();
        folders.sort();
        folders.dedup();
        folders
    }

    /// The rows the list shows: all, or those under the folder chosen.
    pub fn shown_worktrees(&self) -> Vec<&crate::board::WorktreeRow> {
        let folder = &self.worktrees_folder;
        self.worktrees
            .iter()
            .flat_map(|v| v.rows.iter())
            .filter(|r| folder.as_ref().is_none_or(|f| r.under == *f))
            .collect()
    }

    /// Which of the rows shown is chosen: the one picked, else the first.
    fn worktree_index(&self) -> usize {
        let rows = self.shown_worktrees();
        self.worktrees_pick
            .as_ref()
            .and_then(|p| rows.iter().position(|r| r.path == *p))
            .unwrap_or(0)
    }

    /// Chooses the row `by` rows down (up when negative), as far as there are rows.
    pub fn move_worktree_pick(&mut self, by: i32) {
        let rows = self.shown_worktrees();
        if rows.is_empty() {
            return;
        }
        let at = (self.worktree_index() as i64 + i64::from(by)).clamp(0, rows.len() as i64 - 1);
        self.worktrees_pick = Some(rows[at as usize].path.clone());
    }

    /// A key in the list: the arrows choose, Shift+Tab narrows it to the next folder,
    /// Enter opens the plan to remove the one chosen, Escape closes it.
    fn worktrees_key(&mut self, cmd: Cmd) -> Effect {
        match cmd {
            Cmd::Up => self.move_worktree_pick(-1),
            Cmd::Down => self.move_worktree_pick(1),
            Cmd::Scroll(pages) => {
                let page = self.worktrees_page();
                self.move_worktree_pick(-pages * page)
            }
            Cmd::Base => {
                // The next folder by name, then all again.
                let folders = self.worktree_folders();
                self.worktrees_folder = match &self.worktrees_folder {
                    None => folders.first().cloned(),
                    Some(now) => folders.iter().find(|f| *f > now).cloned(),
                };
                self.worktrees_pick = None;
                self.worktrees_top.set(0);
            }
            Cmd::Open => {
                let rows = self.shown_worktrees();
                let Some(row) = rows.get(self.worktree_index()) else {
                    return Effect::None;
                };
                self.worktrees_pick = Some(row.path.clone());
                // Step 1's plan and word, over the list; the list comes back after it.
                self.input = Some(Input {
                    remove: true,
                    worktrees: false,
                    ..Input::worktrees()
                });
                self.removal_top = 0;
                return Effect::RemoveListed;
            }
            Cmd::Cancel | Cmd::Toggle => {
                self.input = None;
                self.worktrees = None;
                return Effect::CloseWorktrees;
            }
            _ => {}
        }
        Effect::None
    }

    /// How many rows a page of the list is: as many as the box showed.
    fn worktrees_page(&self) -> i32 {
        (self.removal_room.get().max(1)) as i32
    }

    /// The list of worktrees that could go, where the plan's box stands: a head line, then
    /// a row each, those that could go first. The chosen row is bright.
    fn worktrees_box(&self, r: &mut Renderer) {
        let (w, h) = r.size();
        let s = self.scale;
        let px = (14.0 * s).round();
        let m = r.metrics(px);
        let pad = (12.0 * s).round();
        let row = m.ch + pad * 0.5;
        let by = (h * 0.12).round();
        let view = self.worktrees.clone().unwrap_or_default();
        let rows = self.shown_worktrees();
        let pick = self.worktree_index();
        // Room below the three lines on top; a longer list scrolls with the choice.
        let room = (((h - by - 2.0 * pad) / row).floor() as usize)
            .saturating_sub(5)
            .max(3);
        self.removal_room.set(room);
        let mut top = self
            .worktrees_top
            .get()
            .min(rows.len().saturating_sub(room));
        if pick < top {
            top = pick;
        } else if pick >= top + room {
            top = pick + 1 - room;
        }
        self.worktrees_top.set(top);
        let end = (top + room).min(rows.len());
        let bw = (m.cw * 150.0 + 2.0 * pad).min(w - 4.0 * pad);
        let bx = ((w - bw) / 2.0).round();
        let scrolls = rows.len() > room;
        let body = 3 + (end - top).max(1) + usize::from(scrolls);
        let bh = row * body as f32 + 1.5 * pad;
        let b = (2.0 * s).round();
        r.rect(bx - b, by - b, bw + 2.0 * b, bh + 2.0 * b, SELECTED, 1.0);
        r.rect(bx, by, bw, bh, STRIP, 1.0);
        let cols = ((bw - 2.0 * pad) / m.cw).max(1.0) as usize;
        let (x, mut y) = (bx + pad, by + pad);
        let lead = r.text(x, y, px, TEXT, "worktrees that could go  ");
        r.text(
            x + lead,
            y,
            px,
            DIM,
            &clip(&view.head, cols.saturating_sub(25)),
        );
        y += row;
        let folders = self.worktree_folders();
        let folder = match &self.worktrees_folder {
            Some(f) => format!("under {f} only"),
            None => format!("under any of {} folders", folders.len()),
        };
        let said = match &view.busy {
            Some(busy) => format!("{folder}  ·  {busy}…"),
            None => folder,
        };
        r.text(x, y, px, DIM, &clip(&said, cols));
        y += row;
        // Columns: name, branch, folder, idle, pull request, size, then why not or "could go".
        let widths = [18, 20, 24, 6, 13, 9];
        let head = ["name", "branch", "under", "idle", "pull request", "size"];
        let mut cx = x;
        for (title, width) in head.iter().zip(widths) {
            r.text(cx, y, px, DIM, title);
            cx += m.cw * (width + 1) as f32;
        }
        y += row;
        if rows.is_empty() {
            r.text(x, y, px, DIM, "none yet");
        }
        for (i, wt) in rows[top..end].iter().enumerate() {
            let chosen = top + i == pick;
            if chosen {
                r.rect(
                    bx + pad * 0.5,
                    y - pad * 0.25,
                    bw - pad,
                    row,
                    HERE_BAND,
                    1.0,
                );
            }
            let color = match (chosen, wt.against.is_none()) {
                (true, _) | (false, true) => TEXT,
                (false, false) => DIM,
            };
            let cells = [&wt.name, &wt.branch, &wt.under, &wt.idle, &wt.pr, &wt.size];
            let mut cx = x;
            for (cell, width) in cells.iter().zip(widths) {
                r.text(cx, y, px, color, &clip(cell, width));
                cx += m.cw * (width + 1) as f32;
            }
            let left = cols.saturating_sub(widths.iter().sum::<usize>() + widths.len());
            let (why, tone) = match (&wt.against, wt.read) {
                (_, false) => ("reading".to_string(), DIM),
                (None, true) => ("could go".to_string(), TEXT),
                (Some(why), true) => (why.clone(), DIM),
            };
            r.text(cx, y, px, tone, &clip(&why, left));
            y += row;
        }
        let below = rows.len() - end;
        if top > 0 || below > 0 {
            let said = format!("{top} above, {below} below: up/down, page up/down or the wheel");
            r.text(x, y, px, DIM, &said);
        }
    }

    /// The line the user types into, over whatever is shown: to find a terminal, or to
    /// name a new worktree and say what its agent should do first.
    fn line<T: Tile>(&self, r: &mut Renderer, input: &Input, sessions: &[T], list: &[Item]) {
        if input.remove {
            return self.removal_box(r, input, list);
        }
        if input.worktrees {
            return self.worktrees_box(r);
        }
        let (w, h) = r.size();
        let s = self.scale;
        let px = (14.0 * s).round();
        let m = r.metrics(px);
        let pad = (12.0 * s).round();
        let found = if input.find {
            find_all(list, &self.others, &input.text)
        } else {
            Vec::new()
        };
        let picks = if input.parent {
            parent_picks(list, self.cursor, &input.text)
        } else {
            Vec::new()
        };
        let rows = found.len().min(8);
        // The line for a new worktree says more on its second row: where it comes off
        // from, the model and their keys.
        let new_work = !input.find && !input.agent && !input.parent && !input.launch;
        // Wider by what `default` says about itself (#145), so the keys after it still fit.
        let said = self.model_label(input, list).chars().count();
        let more = said.saturating_sub("default".len()) as f32;
        let chars = if new_work { 96.0 + more } else { 72.0 };
        let bw = (m.cw * chars + 2.0 * pad).min(w - 4.0 * pad);
        let fits = match input.launch {
            true => launches(&self.launchers, here(list, self.cursor), &input.text),
            false => Vec::new(),
        };
        // The picked launcher's prompt, whole: it is what the agent is told first.
        let cols = ((bw - 2.0 * pad) / m.cw).max(1.0) as usize;
        let whole = fits
            .get(input.pick.min(fits.len().saturating_sub(1)))
            .map(|(_, prompt)| wrap_whole(prompt, cols))
            .unwrap_or_default();
        let extra = match (input.find, input.parent) {
            (true, _) => rows,
            (_, true) => picks.len().clamp(1, 8),
            _ if input.launch && whole.is_empty() => fits.len().clamp(1, 8),
            _ if input.launch => fits.len().min(8) + 1 + whole.len(),
            _ => 1,
        };
        let bh = m.ch * (1 + extra) as f32 + (extra as f32 + 2.0) * pad * 0.5 + pad;
        let (bx, by) = (((w - bw) / 2.0).round(), (h * 0.18).round());
        let b = (2.0 * s).round();
        r.rect(bx - b, by - b, bw + 2.0 * b, bh + 2.0 * b, SELECTED, 1.0);
        r.rect(bx, by, bw, bh, STRIP, 1.0);
        let mut y = by + pad;
        let label = match (input.find, input.parent) {
            (true, _) => "find  ".to_string(),
            (_, true) => {
                let name = list.get(self.cursor).map_or("", |i| i.group.name.as_str());
                format!("{} stands under  ", clip(name, 24))
            }
            _ if input.agent => "agent  ".to_string(),
            _ if input.launch => "launch  ".to_string(),
            _ => "new worktree  ".to_string(),
        };
        let mut x = bx + pad;
        x += r.text(x, y, px, DIM, &label);
        if input.text.is_empty() {
            let hint = match (input.find, input.parent) {
                (true, _) => "a few letters of a name, branch or title",
                (_, true) => "a few letters to narrow, arrows, enter",
                _ if input.agent => "what it should do first, or nothing",
                _ if input.launch => "a link, then words if you want",
                _ => "its name, then what the agent should do first",
            };
            r.rect(x, y, (2.0 * s).round(), m.ch, TEXT, 1.0);
            r.text(x + m.cw, y, px, DIM, hint);
        } else {
            let room = ((bx + bw - pad - x) / m.cw) as usize;
            let shown: String = {
                // The end of a long line is what is being typed.
                let chars: Vec<char> = input.text.chars().collect();
                let from = chars.len().saturating_sub(room.saturating_sub(1));
                chars[from..].iter().collect()
            };
            x += r.text(x, y, px, TEXT, &shown);
            r.rect(x, y, (2.0 * s).round(), m.ch, TEXT, 1.0);
        }
        y += m.ch + pad * 0.5;
        if input.launch {
            let note = match (self.launchers.is_empty(), input.text.trim().is_empty()) {
                (true, _) => {
                    "no launchers yet: add them to .remora/launchers.json or remora's state folder"
                }
                (_, true) => "paste a link: the launchers that take it show here",
                _ => "no launcher takes this link",
            };
            if fits.is_empty() {
                r.text(bx + pad, y, px, DIM, note);
            }
            let pick = input.pick.min(fits.len().saturating_sub(1));
            for (row, (l, prompt)) in fits.iter().take(8).enumerate() {
                if row == pick {
                    r.rect(bx, y - pad * 0.25, bw, m.ch + pad * 0.5, DEFAULT_BG, 1.0);
                }
                let mut x = bx + pad;
                x += r.text(x, y, px, TEXT, &clip(&l.label, 20)) + m.cw * 2.0;
                let model = match l.model {
                    Some(m) => m.to_string(),
                    None => self.default_label(here(list, self.cursor), false),
                };
                x += r.text(x, y, px, DIM, &model) + m.cw * 2.0;
                let from = if l.repo.is_some() { "repo" } else { "mine" };
                x += r.text(x, y, px, DIM, from) + m.cw * 2.0;
                let room = ((bx + bw - pad - x) / m.cw).max(0.0) as usize;
                r.text(x, y, px, DIM, &clip(prompt, room));
                y += m.ch + pad * 0.5;
            }
            if !whole.is_empty() {
                y += m.ch + pad * 0.5;
                r.text(
                    bx + pad,
                    y - m.ch - pad * 0.25,
                    px,
                    DIM,
                    "enter starts an agent with:",
                );
                for part in &whole {
                    r.text(bx + pad, y, px, TEXT, part);
                    y += m.ch + pad * 0.5;
                }
            }
            return;
        }
        if input.parent {
            let pick = input.pick.min(picks.len().saturating_sub(1));
            if picks.is_empty() {
                r.text(bx + pad, y, px, DIM, "nothing fits");
            }
            for (row, p) in picks.iter().take(8).enumerate() {
                if row == pick {
                    r.rect(bx, y - pad * 0.25, bw, m.ch + pad * 0.5, DEFAULT_BG, 1.0);
                }
                let mut x = bx + pad;
                let (name, note) = match p {
                    Pick::Automatic => ("Automatic".to_string(), "what remora knows".to_string()),
                    Pick::NoParent => ("No parent".to_string(), "at the top".to_string()),
                    Pick::Group(i) => (
                        list[*i].group.name.clone(),
                        list[*i].group.branch.clone().unwrap_or_default(),
                    ),
                };
                if let Pick::Group(i) = p {
                    let state = list[*i].state;
                    x += r.text(x, y, px, light(state), mark(state)) + m.cw;
                }
                x += r.text(x, y, px, TEXT, &clip(&name, 28)) + m.cw * 2.0;
                let room = ((bx + bw - pad - x) / m.cw).max(0.0) as usize;
                r.text(x, y, px, DIM, &clip(&note, room));
                y += m.ch + pad * 0.5;
            }
            return;
        }
        if !input.find {
            let from = list.get(self.cursor).map(|i| i.group.name.clone());
            let model = self.model_label(input, list);
            let place = from.unwrap_or_else(|| "here".into());
            let text = match input.agent {
                true => format!("in {place}    tab  model: {model}    enter  start it"),
                false => {
                    let off = match input.base {
                        Base::Here => place,
                        Base::Main => "the main worktree".into(),
                        Base::Origin => "origin, fetched first".into(),
                    };
                    format!(
                        "off {off}   shift+tab  from   tab  model: {model}   enter  make it   no prompt: a shell"
                    )
                }
            };
            r.text(
                bx + pad,
                y,
                px,
                DIM,
                &clip(&text, ((bw - 2.0 * pad) / m.cw) as usize),
            );
            return;
        }
        let parents = parent_names(list);
        let pick = input.pick.min(rows.saturating_sub(1));
        for (row, found) in found.iter().take(8).enumerate() {
            if row == pick {
                r.rect(bx, y - pad * 0.25, bw, m.ch + pad * 0.5, DEFAULT_BG, 1.0);
            }
            let i = match found {
                Found::Tile(i) => i,
                Found::Other(j) => {
                    // Not on the board: no light of its own, only where it is.
                    let other = &self.others[*j];
                    let mut x = bx + pad;
                    x += r.text(x, y, px, DIM, mark(State::Dormant)) + m.cw;
                    x += r.text(x, y, px, TEXT, &clip(&other.name, 28)) + m.cw * 2.0;
                    let text = match &other.branch {
                        Some(branch) => format!("not on the board  {branch}"),
                        None => "not on the board".to_string(),
                    };
                    let room = ((bx + bw - pad - x) / m.cw).max(0.0) as usize;
                    r.text(x, y, px, DIM, &clip(&text, room));
                    y += m.ch + pad * 0.5;
                    continue;
                }
            };
            let state = sessions[*i].state();
            let mut x = bx + pad;
            x += r.text(x, y, px, light(state), mark(state)) + m.cw;
            let group = &list[*i].group;
            let named = full_name(&group.name, parents[*i].as_deref());
            x += r.text(x, y, px, TEXT, &clip(&named, 28)) + m.cw * 2.0;
            let title = if state == State::Dormant {
                "no terminal".to_string()
            } else {
                list[*i].title.clone()
            };
            let room = ((bx + bw - pad - x) / m.cw).max(0.0) as usize;
            r.text(x, y, px, DIM, &clip(&title, room));
            y += m.ch + pad * 0.5;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn card(
        &self,
        r: &mut Renderer,
        rect: Rect,
        session: &dyn Tile,
        selected: bool,
        z: f32,
        others: &[Item],
        index: usize,
    ) {
        let s = self.scale;
        let rect = Rect {
            x: rect.x.round(),
            y: rect.y.round(),
            w: rect.w.round(),
            h: rect.h.round(),
        };
        if z < 1.0 {
            let (b, color) = if selected {
                ((2.0 * s).round(), SELECTED)
            } else if session.state() == State::NeedsYou {
                // The one thing that must not be missed gets the one loud colour.
                ((2.0 * s).round(), NEED)
            } else {
                (s.round().max(1.0), BORDER)
            };
            r.rect(
                rect.x - b,
                rect.y - b,
                rect.w + 2.0 * b,
                rect.h + 2.0 * b,
                color,
                1.0,
            );
        }
        // Nothing of a card leaves it, whatever size its terminal has.
        r.clip(rect.x, rect.y, rect.w, rect.h, |r| {
            self.card_inside(r, rect, session, selected, z, others, index)
        });
    }

    /// A card within its frame: the strip and the terminal.
    #[allow(clippy::too_many_arguments)]
    fn card_inside(
        &self,
        r: &mut Renderer,
        rect: Rect,
        session: &dyn Tile,
        selected: bool,
        z: f32,
        others: &[Item],
        index: usize,
    ) {
        let s = self.scale;
        r.rect(rect.x, rect.y, rect.w, rect.h, DEFAULT_BG, 1.0);

        // The strip: light, title, and on the right the state (or, in focus, every
        // session's light, so the others stay in sight).
        let px = self.label_px();
        let m = r.metrics(px);
        let strip_h = self.strip_h(r);
        let pad = (8.0 * s).round();
        let ty = rect.y + ((strip_h - m.ch) / 2.0).round();
        r.rect(rect.x, rect.y, rect.w, strip_h, STRIP, 1.0);
        let edge = (4.0 * s).round();
        let hue = worktree_hue(worktree_place(others, index));
        r.rect(rect.x, rect.y, edge, strip_h, hue, 1.0);
        let state = session.state();
        let mut x = rect.x + pad;
        // The user's number for it (#185): a bright neutral box, as a key cap. Hue says
        // the state or the worktree, so it has none.
        if let Some(number) = session.number() {
            let inner = (3.0 * s).round();
            let (bw, bh) = ((m.cw + 2.0 * inner).round(), (m.ch + 2.0 * s).round());
            let by = rect.y + ((strip_h - bh) / 2.0).round();
            r.rect(x, by, bw, bh, NUMBER_BOX, 1.0);
            r.text(x + inner, ty, px, NUMBER_TEXT, &number.to_string());
            x += bw + m.cw;
        }
        x += r.text(x, ty, px, light(state), mark(state)) + m.cw;

        let label = label(session, state);
        // In focus the other sessions are out of sight, so say when one of them waits.
        let waiting = others
            .iter()
            .enumerate()
            .filter(|(i, it)| *i != index && it.state == State::NeedsYou)
            .count();
        let mut back = 0;
        session.screen(&mut |screen| back = screen.scrollback());
        let scrolled = match back {
            0 => String::new(),
            n => format!("{n} lines back \u{b7} shift+pgdn   "),
        };
        // The key that goes there stands in the bottom line.
        let notice = match waiting {
            0 => String::new(),
            1 => "1 needs you   ".to_string(),
            n => format!("{n} need you   "),
        };
        let row = Lights::new(others, index, &self.elsewhere);
        let dots = &row.pieces;
        let dots_len: usize = dots.iter().map(|(text, _)| text.chars().count()).sum();
        let focus_chars = scrolled.chars().count() + notice.chars().count() + dots_len;
        // In focus the right end says what goes on elsewhere; in a column beside others
        // only when that takes at most half the strip, else the state, as on a tile.
        let wide = z >= 1.0 && r.text_width(px, focus_chars) <= rect.w * 0.5;
        // Beside others, the one that takes the keys still says when another waits.
        let notice = match wide || (z >= 1.0 && selected) {
            true => notice,
            false => String::new(),
        };
        // On a narrow tile the label gives way to the title, a piece at a time.
        let label = if wide {
            label
        } else {
            let all = ((rect.x + rect.w - pad - m.cw - x) / m.cw).floor().max(0.0) as usize;
            let all = all.saturating_sub(notice.chars().count());
            let title = session.title().chars().count();
            tile_label(&label, title, all, state == State::NeedsYou)
        };
        let right_chars = if wide {
            focus_chars
        } else {
            notice.chars().count() + label.chars().count()
        };
        let right_w = r.text_width(px, right_chars);
        let room = ((rect.x + rect.w - pad - right_w - m.cw - x) / m.cw)
            .floor()
            .max(0.0);
        // The pull request says more than the end of a long title, so it gets its room first.
        let badge = session.badge();
        let reserve = badge
            .as_ref()
            .filter(|_| z >= 1.0)
            .map_or(0, |b| b.text.chars().count() + 2);
        let room = room as usize;
        let title = clip(
            &session.title(),
            room.saturating_sub(reserve).max(room.min(12)),
        );
        x += r.text(x, ty, px, TEXT, &title) + m.cw * 2.0;
        // Where it works and how its pull request stands, as far as there is room.
        let mut used = title.chars().count() + 2;
        // Where it works; under another worktree, that one first: `parent › place`.
        let parent = parent_names(others).swap_remove(index);
        if let Some(place) = session
            .place()
            // A tile named after its folder (one without a terminal) shows only its branch.
            .map(|p| match p.strip_prefix(&format!("{title} @ ")) {
                Some(branch) => branch.to_string(),
                None => p,
            })
            .filter(|p| z >= 1.0 && !title.contains(p.as_str()))
            .map(|p| full_name(&p, parent.as_deref()))
        {
            if room >= used + reserve + place.chars().count() {
                x += r.text(x, ty, px, DIM, &place) + m.cw * 2.0;
                used += place.chars().count() + 2;
            }
        }
        if let Some(badge) = badge.filter(|_| z >= 1.0) {
            if room > used + badge.text.chars().count() {
                x += r.text(x, ty, px, tone(badge.tone), &badge.text) + m.cw * 2.0;
                used += badge.text.chars().count() + 2;
            }
        }
        // In focus the right end shows the lights, not the label: what the label says
        // that the title line must not lose goes here. A program that ended in front of
        // the user stays when they did not end it, and says so (#189).
        if wide && state == State::Ended && room > used + word(State::Ended).len() {
            x += r.text(x, ty, px, DIM, word(State::Ended)) + m.cw * 2.0;
            used += word(State::Ended).len() + 2;
        }
        if let Some(pid) = session.outside().filter(|_| wide) {
            let text = format!("agent runs outside remora, pid {pid}");
            if room > used + text.chars().count() {
                r.text(x, ty, px, DIM, &text);
            }
        }
        let mut rx = rect.x + rect.w - pad - right_w;
        if wide {
            rx += r.text(rx, ty, px, TEXT, &scrolled);
            rx += r.text(rx, ty, px, NEED, &notice);
            // Where each piece starts, so the band and the line can go under the text.
            let mut at = Vec::with_capacity(dots.len() + 1);
            let mut px_x = rx;
            for (text, _) in dots {
                at.push(px_x);
                px_x += r.text_width(px, text.chars().count());
            }
            at.push(px_x);
            // This worktree: a raised band, as a tab stands out of a tab bar.
            let (a, b) = row.band;
            r.rect(at[a], rect.y, at[b] - at[a], strip_h, HERE_BAND, 1.0);
            // This terminal: the line that marks the one that takes the keys elsewhere,
            // bright when this card takes them, dim in a column beside it.
            let line = (2.0 * s).round();
            let color = if selected { SELECTED } else { DIM };
            // A third of a cell past the light on each side, into the space around it.
            let reach = (m.cw / 3.0).round();
            let (dx, dw) = (at[row.here] - reach, m.cw + 2.0 * reach);
            r.rect(dx, rect.y + strip_h - line, dw, line, color, 1.0);
            // Open in another view of the window: a dim line, so a step there (which
            // moves the keys to that view) comes as no surprise.
            for p in &row.open {
                r.rect(at[*p] - reach, rect.y + strip_h - line, dw, line, DIM, 1.0);
            }
            for (text, color) in dots {
                rx += r.text(rx, ty, px, *color, text);
            }
        } else {
            rx += r.text(rx, ty, px, NEED, &notice);
            let color = if state == State::NeedsYou { NEED } else { DIM };
            r.text(rx, ty, px, color, &label);
        }

        // The terminal: as large as fits. In focus that is the base size; a tile gets a
        // miniature of the same grid where one can read it, else the last lines.
        let inset = self.inset();
        let (aw, ah) = (rect.w - 2.0 * inset, rect.h - strip_h - 2.0 * inset);
        let (cols, rows) = session.grid();
        let max_px = if session.fixed_size() {
            self.base_px() * 3.0
        } else {
            self.base_px()
        };
        let size = self.label_px();
        let body = self.body(
            r.metrics(100.0),
            r.metrics(size),
            (cols, rows),
            (aw, ah),
            max_px,
            z < 1.0 && !session.whole_screen(),
        );
        let px = match body {
            Body::Miniature(px) => px,
            _ => r.fit_px(cols, rows, aw, ah, max_px).max(1.0),
        };
        let tm = r.metrics(px);
        // Tiles centre their miniature; in focus the grid starts at the corner.
        let slack_x = (aw - tm.cw * cols as f32).max(0.0) * 0.5 * (1.0 - z);
        let slack_y = (ah - tm.ch * rows as f32).max(0.0) * 0.5 * (1.0 - z);
        let (tx, ty) = (rect.x + inset + slack_x, rect.y + strip_h + inset + slack_y);
        let marked = z >= 1.0 || selected;
        match body {
            Body::Lines(across, down) => session.screen(&mut |screen| {
                let cursor = cursor_of(screen).filter(|_| marked);
                let lines = tail(screen, across, down, cursor);
                let (x, y) = (rect.x + inset, rect.y + strip_h + inset);
                r.lines(screen, &lines, x, y, size, marked);
            }),
            Body::Miniature(px) => {
                session.screen(&mut |screen| r.terminal(screen, tx, ty, px, marked))
            }
            Body::Nothing => {}
        }
        // Side by side, only the terminal that types holds the mark and the mouse.
        if z >= 1.0 && selected {
            self.term
                .set(Some((tx.round(), ty.round(), tm.cw, tm.ch, rows, cols)));
            if let Some(((r1, c1), (r2, c2))) = self.selection {
                for row in r1..=r2.min(rows.saturating_sub(1)) {
                    let from = if row == r1 { c1 } else { 0 };
                    let to = if row == r2 { c2 + 1 } else { cols };
                    let (x, y) = (
                        tx.round() + from as f32 * tm.cw,
                        ty.round() + row as f32 * tm.ch,
                    );
                    let w = to.saturating_sub(from) as f32 * tm.cw;
                    r.rect(x, y, w, tm.ch, MARK, 0.4);
                }
            }
            // Words an input method has not handed over yet sit on the cursor, underlined,
            // so it is plain they are not in the terminal.
            if let Some(text) = self.preedit.as_deref().filter(|t| !t.is_empty()) {
                let mut at = (0, 0);
                session.screen(&mut |s| at = s.cursor_position());
                let (row, col) = at;
                let (x, y) = (
                    tx.round() + col as f32 * tm.cw,
                    ty.round() + row as f32 * tm.ch,
                );
                let w = tm.cw * text.chars().count() as f32;
                r.rect(x, y, w, tm.ch, PREEDIT_BG, 1.0);
                r.text(x, y, px, PREEDIT, text);
                let t = (px / 14.0).round().max(1.0);
                r.rect(x, y + tm.ch - 2.0 * t, w, t, PREEDIT, 1.0);
            }
        }
        // What has ended steps back, but stays readable.
        if state == State::Ended && z < 1.0 {
            let (y, h) = (rect.y + strip_h, rect.h - strip_h);
            r.rect(rect.x, y, rect.w, h, DEFAULT_BG, 0.5 * (1.0 - z));
        }
    }

    /// The cell of the terminal in focus under a point of the window, as row and column.
    /// Points outside count as the nearest cell. None before the first frame in focus.
    /// Where a cell of the terminal in focus was drawn, in window pixels: so an input
    /// method can put its own window beside the cursor.
    pub fn cell_rect(&self, row: u16, col: u16) -> Option<(f32, f32, f32, f32)> {
        let (ox, oy, cw, ch, _, _) = self.term.get().filter(|_| self.mode == Mode::Focus)?;
        Some((ox + col as f32 * cw, oy + row as f32 * ch, cw, ch))
    }

    pub fn cell_at(&self, x: f32, y: f32) -> Option<(u16, u16)> {
        let (ox, oy, cw, ch, rows, cols) = self.term.get().filter(|_| self.mode == Mode::Focus)?;
        let cell = |at: f32, size: f32, count: u16| {
            ((at / size).floor().max(0.0) as u16).min(count.saturating_sub(1))
        };
        Some((cell(y - oy, ch, rows), cell(x - ox, cw, cols)))
    }

    /// Paints the whole window. The caller has started the frame.
    pub fn draw<T: Tile>(&mut self, r: &mut Renderer, sessions: &[T], now: u64) {
        let (w, h) = r.size();
        let s = self.scale;
        let z = self.z(now);
        if !self.animating(now) {
            self.anim = None;
        }
        let px = (13.0 * s).round();
        let m = r.metrics(px);
        let list = items(sessions);
        if sessions.is_empty() {
            let text = "no terminals    n  shell    a  agent    w  new worktree";
            let tw = r.text_width(px, text.chars().count());
            r.text((w - tw) / 2.0, (h - m.ch) / 2.0, px, DIM, text);
            self.draw_view_mark(r);
            self.draw_bottom(r, &list);
            if self.keys {
                self.draw_keys(r, &list);
            }
            if let Some(input) = &self.input {
                self.line(r, input, sessions, &list);
            }
            self.draw_offline(r);
            return;
        }
        self.cursor = self.cursor.min(sessions.len() - 1);
        let focus_key = self.focus_key(&list);
        self.hold_news(focus_key.as_deref());
        let states: Vec<State> = list.iter().map(|i| i.state).collect();
        let plan = self.plan(&list, w, h);
        // In focus the terminals get the window less the bottom line, and less the band
        // of their worktree's pinned items at the top.
        let band = self.band_h(&list[self.cursor].group.key);
        // The row of numbered terminals: under the header on the board, at the very top in
        // focus, moving with the zoom.
        let row = self.row_h(&list);
        let full = Rect {
            x: 0.0,
            y: row + band,
            w,
            h: h - self.foot_h() - band - row,
        };

        if z < 1.0 {
            // Header: what needs a look, counted.
            let margin = 18.0 * s;
            let y = ((HEADER_H * s - m.ch) / 2.0).round();
            let mut x = margin;
            x += r.text(x, y, px, DIM, "remora") + m.cw * 3.0;
            for state in URGENCY {
                let count = states.iter().filter(|st| **st == state).count();
                if count > 0 {
                    x += r.text(x, y, px, light(state), mark(state)) + m.cw;
                    let word = match (state, count) {
                        (State::NeedsYou, 2..) => "need you",
                        _ => word(state),
                    };
                    x += r.text(x, y, px, TEXT, &format!("{count} {word}")) + m.cw * 3.0;
                }
            }
            // The worktrees left off the board: counted, never a tile or a light each.
            if !self.others.is_empty() {
                let n = self.others.len();
                let what = if n == 1 { "worktree" } else { "worktrees" };
                x += r.text(x, y, px, DIM, &format!("{n} other {what}: / to find")) + m.cw * 3.0;
            }
            // News about remora itself, at the right end: never a light, never loud. Before
            // it, what team programs say (a login that ends), as far as there is room.
            let mut end = w - margin;
            if let Some(note) = &self.update {
                // Room for an update that waits for background work in 10 terminals.
                let note = clip(note, 68);
                end -= note.chars().count() as f32 * m.cw;
                r.text(end, y, px, DIM, &note);
                end -= m.cw * 3.0;
            }
            for line in self.team.header.iter().rev() {
                let line = clip(line, 80);
                let at = end - line.chars().count() as f32 * m.cw;
                if at < x {
                    break;
                }
                r.text(at, y, px, TEXT, &line);
                end = at - m.cw * 3.0;
            }
            let parents = parent_names(&list);
            let counted = !given(&list);
            for band in &plan.bands {
                r.rect(band.x, band.y, band.w, band.h, STRIP, 0.55);
            }
            for (number, (first, len, head)) in plan.heads.iter().enumerate() {
                let tiles = &sessions[*first..first + len];
                let selected = (*first..first + len).contains(&self.cursor);
                self.heading(
                    r,
                    number + 1,
                    counted,
                    *head,
                    tiles,
                    selected,
                    parents[*first].as_deref(),
                );
            }
            // Nothing runs: one line on how to start, under the board.
            if states.iter().all(|s| *s == State::Dormant) {
                let bottom = plan.rects.iter().map(|r| r.y + r.h).fold(0.0, f32::max);
                let x = plan.rects.first().map_or(margin, |r| r.x);
                let text =
                    "w new worktree with an agent  \u{b7}  a agent here  \u{b7}  n shell here";
                r.text(x, (bottom + m.ch * 1.5).round(), px, DIM, text);
            }
            let shown = self.shown(&list);
            for (i, session) in sessions.iter().enumerate() {
                let hidden = states[i] == State::Dormant || (shown.contains(&i) && z != 0.0);
                if !hidden {
                    let selected = i == self.cursor;
                    self.card(r, plan.rects[i], session, selected, 0.0, &list, i);
                }
            }
        }
        if z > 0.0 && states[self.cursor] != State::Dormant {
            let shown = self.shown(&list);
            let mut cols = self.columns(w, full.h, shown.len());
            for c in &mut cols {
                c.y += row + band;
            }
            if z >= 1.0 && band > 0.0 {
                self.band(r, &list[self.cursor].group.key, w, row);
            }
            // The selected one last: the cell under the mouse is its.
            let mut order: Vec<usize> = (0..shown.len()).collect();
            order.sort_by_key(|k| shown[*k] == self.cursor);
            for k in order {
                let i = shown[k];
                let to = if shown.len() > 1 { cols[k] } else { full };
                let rect = plan.rects[i].lerp(to, z);
                let selected = i == self.cursor;
                self.card(r, rect, &sessions[i], selected, z, &list, i);
                if shown.len() > 1 {
                    let line = (2.0 * self.scale).round();
                    let y = rect.y + self.strip_h(r) - line;
                    if selected {
                        // The one that takes the keys: a bright line under its strip.
                        r.rect(rect.x, y, rect.w, line, SELECTED, z);
                    } else {
                        // The others step back a little.
                        r.rect(rect.x, rect.y, rect.w, rect.h, DEFAULT_BG, 0.3 * z);
                    }
                }
            }
        }
        let top = (HEADER_H * s * (1.0 - z)).round();
        self.draw_row(r, &list, top, w);
        self.draw_view_mark(r);
        self.draw_bottom(r, &list);
        if self.keys {
            self.draw_keys(r, &list);
        }
        if let Some(input) = &self.input {
            self.line(r, input, sessions, &list);
        }
        self.draw_offline(r);
    }

    /// The row of numbered terminals (#185), in the order of their numbers, each with its
    /// light and name: `0 ● lead   1 ● design`. A line under the selected one, as the strip
    /// in focus marks the terminal you are in.
    fn draw_row(&mut self, r: &mut Renderer, items: &[Item], top: f32, w: f32) {
        self.row_at = None;
        let row = self.row_h(items);
        if row == 0.0 {
            return;
        }
        let s = self.scale;
        let px = self.label_px();
        let m = r.metrics(px);
        let inner = (3.0 * s).round();
        let bh = (m.ch + 2.0 * s).round();
        r.rect(0.0, top, w, row, BACKDROP, 1.0);
        let ty = top + ((row - m.ch) / 2.0).round();
        let by = top + ((row - bh) / 2.0).round();
        for e in self.row_layout(items, w, m.cw) {
            r.rect(e.from, by, e.box_w, bh, NUMBER_BOX, 1.0);
            r.text(e.from + inner, ty, px, NUMBER_TEXT, &e.number.to_string());
            let state = items[e.index].state;
            let at = e.from + e.box_w + m.cw;
            r.text(at, ty, px, light(state), mark(state));
            r.text(at + 2.0 * m.cw, ty, px, TEXT, &e.name);
            if e.index == self.cursor {
                let line = (2.0 * s).round();
                r.rect(e.from, by + bh + line, e.to - e.from, line, SELECTED, 1.0);
            }
        }
        self.row_at = Some((top, m.cw));
    }

    /// Where each entry of the row stands, for a window `w` wide and characters `cw`
    /// wide. Names are cut, the longest first, until all fit; where even short ones would
    /// not, the number and light stand alone.
    pub(crate) fn row_layout(&self, items: &[Item], w: f32, cw: f32) -> Vec<RowEntry> {
        let s = self.scale;
        let margin = (18.0 * s).round();
        let box_w = (cw + 2.0 * (3.0 * s).round()).round();
        let sep = 3.0 * cw;
        let order = numbered_order(items);
        let n = order.len() as f32;
        // The number's box, a space, the light and a space before each name.
        let fixed = box_w + 3.0 * cw;
        let room = ((w - 2.0 * margin - n * fixed - (n - 1.0) * sep) / cw).floor();
        let lens: Vec<usize> = order
            .iter()
            .map(|(_, i)| items[*i].title.chars().count())
            .collect();
        let fit = fit_names(&lens, room.max(0.0) as usize, ROW_NAME_LEAST)
            .unwrap_or_else(|| vec![0; lens.len()]);
        let mut x = margin;
        let mut out = Vec::with_capacity(order.len());
        for (k, (number, index)) in order.into_iter().enumerate() {
            let name = clip(&items[index].title, fit[k]);
            let named = if name.is_empty() { 0.0 } else { 1.0 };
            let to = x + box_w + 2.0 * cw + named * cw + name.chars().count() as f32 * cw;
            out.push(RowEntry {
                number,
                index,
                from: x,
                to,
                box_w,
                name,
            });
            x = to + sep;
        }
        out
    }

    /// The numbered terminal whose entry in the row is under a point, laid out as the last
    /// frame drew the row: the tile that has that number now.
    fn row_hit(&self, items: &[Item], w: f32, x: f32, y: f32) -> Option<usize> {
        let (top, cw) = self.row_at?;
        if y < top || y >= top + self.row_h(items) {
            return None;
        }
        // Half the gap counts to the entry on either side: no dead space between them.
        let half = 1.5 * cw;
        self.row_layout(items, w, cw)
            .into_iter()
            .find(|e| x >= e.from - half && x < e.to + half)
            .map(|e| e.index)
    }

    /// The band over the terminals in focus: each pinned item of the worktree with its
    /// state on every stage, by name; news in its colour on its own stage (#132).
    fn band(&self, r: &mut Renderer, key: &str, w: f32, top: f32) {
        let s = self.scale;
        let px = self.label_px();
        let m = r.metrics(px);
        let line = self.band_line();
        let pad = (12.0 * s).round();
        r.rect(0.0, top, w, self.band_h(key), BACKDROP, 1.0);
        let (pins, more) = band_pins(self.team.pins_of(key), &self.held.1);
        let title_w = pins
            .iter()
            .map(|p| p.title.chars().count())
            .max()
            .unwrap_or(0)
            .min(40);
        let mut y = top + (4.0 * s).round() + ((line - m.ch) / 2.0).round();
        for p in &pins {
            let mut x = pad;
            let color = if p.news { TEXT } else { DIM };
            r.text(x, y, px, color, &clip_middle(&p.title, title_w));
            x += m.cw * (title_w + 3) as f32;
            for c in &p.cells {
                let held = self.held.1.contains(&format!("{}@{}", p.id, c.stage));
                let color = if c.news || held { NEWS } else { DIM };
                let cell = format!("{} {}", c.mark.glyph(), clip(&c.stage, 20));
                if x + r.text_width(px, cell.chars().count()) > w - pad {
                    break;
                }
                x += r.text(x, y, px, color, &cell) + m.cw * 2.0;
            }
            y += line;
        }
        if more > 0 {
            r.text(pad, y, px, DIM, &format!("+{more} more"));
        }
    }

    /// The browser view without a connection: nothing of the board shows, as none of it may
    /// hold any more, not a light, not a count; a line in the middle says why (#163).
    fn draw_offline(&self, r: &mut Renderer) {
        let Some(text) = self.offline else {
            return;
        };
        let (w, h) = r.size();
        r.rect(0.0, 0.0, w, h, BACKDROP, 1.0);
        let px = (14.0 * self.scale).round();
        let m = r.metrics(px);
        let pad = (12.0 * self.scale).round();
        // Wrapped, not cut: in a narrow window the end says what to do.
        let cols = (((w - 4.0 * pad) / m.cw) as usize).max(8);
        let lines = wrap_words(text, cols);
        let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        let tw = r.text_width(px, longest);
        let th = m.ch * lines.len() as f32;
        let (x, y) = (((w - tw) / 2.0).max(pad), ((h - th) / 2.0).round());
        r.rect(
            x - pad,
            y - pad,
            tw + 2.0 * pad,
            th + 2.0 * pad,
            PREEDIT_BG,
            1.0,
        );
        for (i, line) in lines.iter().enumerate() {
            r.text(x, y + m.ch * i as f32, px, TEXT, line);
        }
    }

    /// In a split window, which view takes the keys: that one has a bright line along its
    /// top, the others step back (decision 77). Nothing with one view.
    fn draw_view_mark(&self, r: &mut Renderer) {
        if self.views < 2 {
            return;
        }
        let (w, h) = r.size();
        match self.keys_here {
            true => r.rect(0.0, 0.0, w, (2.0 * self.scale).round(), SELECTED, 1.0),
            false => r.rect(0.0, 0.0, w, h, BACKDROP, 0.6),
        }
    }

    /// The bottom line, on every screen: on the board in the band under the tiles, in
    /// focus in the row the terminals leave free.
    fn draw_bottom(&self, r: &mut Renderer, list: &[Item]) {
        let (w, h) = r.size();
        let s = self.scale;
        let px = (13.0 * s).round();
        let m = r.metrics(px);
        let margin = (18.0 * s).round();
        let band = match self.mode {
            Mode::Focus => self.foot_h(),
            Mode::Overview => 36.0 * s,
        };
        r.rect(0.0, h - band, w, band, BACKDROP, 1.0);
        let y = (h - (band + m.ch) / 2.0).round();
        let bottom = self.bottom(list);
        let room = ((w - 2.0 * margin) / m.cw).max(0.0) as usize;
        let lead = clip(&bottom.lead, room);
        let meter = self.meter.as_ref().filter(|_| self.meter_on);
        let bar = (4.0 * s).round().max(2.0);
        let (hints, with_label, with_bars) = match meter {
            Some(meter) => line_and_chart(
                &lead,
                &bottom.hints,
                room,
                meter.label.chars().count(),
                (meter.bars.len() as f32 * bar / m.cw).ceil() as usize,
            ),
            None => (fit_hints(&lead, &bottom.hints, room), false, false),
        };
        if let Some(meter) = meter {
            let bars_w = meter.bars.len() as f32 * bar;
            let label = meter.label.chars().count();
            let color = if meter.loud { tone(Tone::Wait) } else { DIM };
            let mut x = w - margin;
            if with_label {
                x -= label as f32 * m.cw;
                r.text(x, y, px, color, &meter.label);
                x -= m.cw;
            }
            if with_bars {
                x -= bars_w;
                for (k, b) in meter.bars.iter().enumerate() {
                    let tall = (b * m.ch).round().max(1.0);
                    let left = x + k as f32 * bar;
                    r.rect(
                        left,
                        y + m.ch - tall,
                        bar - (1.0 * s).round().max(1.0),
                        tall,
                        color,
                        1.0,
                    );
                }
            }
        }
        let mut x = margin;
        if !lead.is_empty() {
            let color = if bottom.loud { TEXT } else { DIM };
            x += r.text(x, y, px, color, &lead);
        }
        let mut chorded = false;
        for (k, hint) in hints.iter().enumerate() {
            if k > 0 || !lead.is_empty() {
                x += m.cw * 3.0;
            }
            if hint.chord && !chorded {
                x += r.text(x, y, px, DIM, CHORD) + m.cw * 2.0;
                chorded = true;
            }
            x += r.text(x, y, px, TEXT, &hint.key);
            if !hint.does.is_empty() {
                x += m.cw;
                x += r.text(x, y, px, DIM, &hint.does);
            }
        }
    }

    /// Every key there is, on the board and in a terminal, in a box over the window.
    fn draw_keys(&self, r: &mut Renderer, list: &[Item]) {
        let (w, h) = r.size();
        let s = self.scale;
        let px = (14.0 * s).round();
        let m = r.metrics(px);
        let pad = (12.0 * s).round();
        let board = self.board_keys(list, true);
        let focus = self.focus_keys(list, true);
        let key_w = |keys: &[Hint], prefix: usize| {
            keys.iter()
                .map(|k| k.key.chars().count() + if k.chord { prefix } else { 0 })
                .max()
                .unwrap_or(0)
        };
        let prefix = "ctrl+shift+".chars().count();
        let (kb, kf) = (key_w(&board, prefix), key_w(&focus, prefix));
        // Each column as wide as its longest key and what it does, so nothing is cut.
        let does_w = |keys: &[Hint]| keys.iter().map(|k| k.does.chars().count()).max();
        let width = |keys: &[Hint], kw: usize| (kw + 2 + does_w(keys).unwrap_or(0)) as f32;
        let (cb, cf) = (width(&board, kb) * m.cw, width(&focus, kf) * m.cw);
        let rows = board.len().max(focus.len()) + 2;
        let bw = (cb + cf + 4.0 * pad).min(w - 4.0 * pad);
        let bh = rows as f32 * (m.ch * 1.35) + 2.0 * pad;
        let (bx, by) = (((w - bw) / 2.0).round(), ((h - bh) / 2.0).max(pad).round());
        let b = (2.0 * s).round();
        r.rect(bx - b, by - b, bw + 2.0 * b, bh + 2.0 * b, SELECTED, 1.0);
        r.rect(bx, by, bw, bh, STRIP, 1.0);
        let columns = [
            ("on the board", &board, kb, bx + pad, cb),
            ("in a terminal", &focus, kf, bx + 3.0 * pad + cb, cf),
        ];
        for (title, keys, kw, x, col) in columns {
            let mut y = by + pad;
            r.text(x, y, px, DIM, title);
            y += m.ch * 2.0;
            for k in keys.iter() {
                let key = match k.chord {
                    true => format!("ctrl+shift+{}", k.key),
                    false => k.key.clone(),
                };
                r.text(x, y, px, TEXT, &key);
                let room = ((col / m.cw) as usize).saturating_sub(kw + 2);
                r.text(x + (kw + 2) as f32 * m.cw, y, px, DIM, &clip(&k.does, room));
                y += m.ch * 1.35;
            }
        }
    }
}

impl Ui {
    /// What the bottom line says now: the question or news, then the keys that work here,
    /// most needed first. Only keys that would do something on the selection are named.
    pub fn bottom(&self, items: &[Item]) -> Bottom {
        let quiet = |hints| Bottom {
            lead: String::new(),
            loud: false,
            hints,
        };
        if let Some(question) = &self.confirm_quit {
            return Bottom {
                lead: question.clone(),
                loud: true,
                hints: vec![hint("y", "quit", 0), hint("any other key", "no", 0)],
            };
        }
        if self.keys {
            return quiet(vec![hint("any key", "closes", 0)]);
        }
        // The keys are in another view of the window: only how to bring them here.
        if !self.keys_here {
            return quiet(vec![chord("g", "keys here, or a click", 0)]);
        }
        if let Some(input) = &self.input {
            // What went wrong ("no launcher takes this link") stands first; the line stays.
            let lead = match (&self.message, self.dictating) {
                (Some(message), _) => Some(message.clone()),
                (None, true) => Some(DICTATING.to_string()),
                (None, false) => None,
            };
            return Bottom {
                loud: lead.is_some(),
                lead: lead.unwrap_or_default(),
                hints: line_keys(
                    input,
                    &self.model_label(input, items),
                    self.removal.as_ref(),
                ),
            };
        }
        // The keys are in the browser's hidden field: how dictation ends.
        if self.dictating {
            return Bottom {
                lead: DICTATING.into(),
                loud: true,
                hints: vec![
                    hint("esc", "stop", 0),
                    hint("enter, arrows, ctrl+…", "stop, then to the terminal", 0),
                ],
            };
        }
        if self.numbering {
            let item = items.get(self.cursor);
            let title = item.map_or("", |i| i.title.as_str());
            let mut hints = vec![hint("0-9", "give", 0)];
            if let Some(d) = item.and_then(|i| i.number) {
                hints.push(hint(d.to_string(), "take it back", 0));
            }
            hints.push(hint("any other key", "none", 0));
            return Bottom {
                lead: format!("number for \"{}\"?", clip(title, 40)),
                loud: true,
                hints,
            };
        }
        if self.confirm_close {
            let title = items.get(self.cursor).map_or("", |i| i.title.as_str());
            return Bottom {
                lead: format!("close \"{}\"?", clip(title, 40)),
                loud: true,
                hints: vec![hint("y", "yes", 0), hint("any other key", "no", 0)],
            };
        }
        let hints = match self.mode {
            Mode::Focus => self.focus_keys(items, false),
            Mode::Overview => self.board_keys(items, false),
        };
        match &self.message {
            Some(message) => Bottom {
                lead: message.clone(),
                loud: true,
                hints,
            },
            None => quiet(hints),
        }
    }

    /// The keys of the board for the selected tile; with `all`, every key the board has.
    /// Each letter does the same as Ctrl+Shift and that letter in a terminal.
    fn board_keys(&self, items: &[Item], all: bool) -> Vec<Hint> {
        let c = self.cursor.min(items.len().saturating_sub(1));
        let next = next_waiting(items, c);
        let groups = worktrees(items);
        let terminals = terminals_beside(items, c);
        let bare = !all && items.get(c).is_some_and(|i| i.state == State::Dormant);
        let in_worktree = all || items.get(c).is_some_and(|i| !i.group.key.is_empty());
        let band = all || band_moves(items, c, -1) || band_moves(items, c, 1);
        let (open_key, next_key, find_key) = match all {
            true => ("enter, h", "j, tab", "f, /"),
            false => ("enter", "j", "f"),
        };
        let mut keys = Vec::new();
        if items.is_empty() && !all {
            // Nothing on the board yet: only what starts something.
            keys.push(hint("w", "new worktree with an agent", 0));
            keys.push(hint("a", "agent here", 0));
            keys.push(hint("n", "shell here", 0));
        } else if bare {
            // A worktree nobody is in: what can be started there.
            keys.push(hint("enter", "shell here", 0));
            keys.push(hint("a", "agent here", 0));
            keys.push(hint(next_key, next, 1));
            keys.push(hint("w", "new worktree off it", 1));
            keys.push(hint("l", "link", 2));
            keys.push(hint("x", "off the board", 2));
            keys.push(hint(find_key, "find", 1));
            keys.push(hint("p", "parent", 3));
            if band {
                keys.push(hint("shift+up/down", "move worktree", 3));
            }
        } else {
            keys.push(hint(open_key, "open", 0));
            keys.push(hint(next_key, next, 0));
            keys.push(hint(find_key, "find", 1));
            if all {
                keys.push(hint("0-9", "the terminal with that number", 2));
                keys.push(hint("1-9", "worktree, while no number is given", 2));
            } else if given(items) {
                keys.push(hint("0-9", "your terminals", 1));
            } else if groups > 1 {
                keys.push(hint("1-9", "worktree", 2));
            }
            let does = match items.get(c).and_then(|i| i.number) {
                _ if all => "give a number, 0-9; the same again takes it",
                Some(_) => "number, or none",
                None => "number",
            };
            keys.push(hint("k", does, 2));
            if all || terminals > 1 {
                keys.push(hint("s", "side by side", 2));
                let does = if all { "move in its worktree" } else { "move" };
                keys.push(hint("shift+left/right", does, 3));
            }
            if band {
                keys.push(hint("shift+up/down", "move worktree", 3));
            }
            keys.push(hint("b", "back", 4));
            keys.push(hint("n", "shell", 1));
            keys.push(hint("a", "agent", 1));
            keys.push(hint("l", "link", 2));
            keys.push(hint("w", "new worktree", 1));
            keys.push(hint("r", "pull request", 2));
            // Only where there is a thread to open: a key that does nothing is not offered.
            if all || items.get(c).is_some_and(|i| i.thread) {
                keys.push(hint("t", "thread", 4));
            }
            if in_worktree {
                keys.push(hint("p", "parent", 4));
            }
            keys.push(hint("x", "close", 2));
            if self.browser_key || all {
                keys.push(chord("o", "browser view", 4));
            }
            for (key, does, rank) in self.view_keys(all) {
                keys.push(hint(key, does, rank));
            }
        }
        // Only in the list of all keys: the line has no room to spare for it.
        if all {
            keys.push(hint("m", "load chart, or none", 4));
            keys.push(hint("shift+d", "remove worktree", 4));
            keys.push(hint("shift+w", "worktrees that could go", 4));
        }
        if !all {
            keys.push(hint("?", "all keys", 0));
        }
        keys
    }

    /// The keys inside a terminal in focus: Ctrl+Shift and the board's letter; with `all`,
    /// every one there is. The browser view leaves out what the browser keeps for itself
    /// (Ctrl+Shift+N, T, W, and R, which reloads) and what only the window can do.
    fn focus_keys(&self, items: &[Item], all: bool) -> Vec<Hint> {
        let web = self.toggle_key != "ctrl+tab";
        let window = all || !web;
        let c = self.cursor.min(items.len().saturating_sub(1));
        let mut keys = vec![hint("shift+pgup", "scroll back", 3)];
        // Only the browser view needs a key of its own for dictation: the window takes
        // the system's dictation as it is. Before the chords, as it is not one.
        if web {
            keys.push(hint("ctrl+;", "dictate", 3));
        }
        keys.push(chord("h", "board", 0));
        keys.push(chord("j", next_waiting(items, c), 0));
        // The arrows walk every light; side by side needs another terminal in the worktree.
        if all || items.iter().filter(|i| i.state != State::Dormant).count() > 1 {
            keys.push(chord("left/right", "terminal", 1));
        }
        if all || terminals_beside(items, c) > 1 {
            let beside = match (all, self.beside) {
                (true, _) => "side by side, or one",
                (false, true) => "one at a time",
                (false, false) => "side by side",
            };
            keys.push(chord("s", beside, 1));
        }
        if all || worktrees(items) > 1 {
            keys.push(chord("up/down", "worktree", 2));
        }
        if all {
            keys.push(chord("0-9", "the terminal with that number", 3));
            keys.push(chord("1-9", "worktree, while no number is given", 3));
        } else if given(items) {
            keys.push(chord("0-9", "your terminals", 1));
        } else if worktrees(items) > 1 {
            keys.push(chord("1-9", "worktree", 3));
        }
        // An ended terminal has nothing left to do here: closing it comes first.
        let ended = items.get(c).is_some_and(|i| i.state == State::Ended);
        keys.push(chord("x", "close", if ended { 0 } else { 4 }));
        keys.push(chord("f", "find", 1));
        keys.push(chord("b", "back", 2));
        keys.push(chord("l", "link", 2));
        keys.push(chord("a", "agent", 2));
        if window {
            keys.push(chord("r", "pull request", 2));
            keys.push(chord("n", "shell", 2));
            keys.push(chord("w", "worktree", 2));
            if all || items.get(c).is_some_and(|i| i.thread) {
                keys.push(chord("t", "thread", 3));
            }
            keys.push(chord("c", "copy", 3));
            keys.push(chord("v", "paste", 3));
        }
        if all || (self.browser_key && !web) {
            keys.push(chord("o", "browser view", 4));
        }
        for (key, does, rank) in self.view_keys(all) {
            keys.push(chord(key, does, rank));
        }
        keys
    }

    /// The keys of a split window, the same letter on the board and with Ctrl+Shift: only
    /// in the window, since a browser view is one view (another tab is another).
    fn view_keys(&self, all: bool) -> Vec<(&'static str, &'static str, u8)> {
        let window = self.toggle_key == "ctrl+tab";
        let mut keys = Vec::new();
        if !(all || window) {
            return keys;
        }
        if all || self.views < VIEWS_MAX {
            keys.push(("d", "split", 3));
        }
        if all || self.views > 1 {
            keys.push(("g", "other view", 1));
            keys.push(("z", "one view", 3));
        }
        keys
    }

    /// Changes the mode. With no session there is nothing to focus.
    pub fn go(&mut self, mode: Mode, sessions: usize, now: u64) {
        let mode = if sessions == 0 { Mode::Overview } else { mode };
        self.set_mode(mode, now);
    }

    /// Zooms into the next session after the selected one that waits for the user, or,
    /// when none waits, the next with unseen work. Returns false when there is neither.
    fn next_waiting(&mut self, states: &[State], now: u64) -> bool {
        let n = states.len();
        let after = |want: State| {
            (1..n)
                .map(|step| (self.cursor + step) % n)
                .find(|i| states[*i] == want)
        };
        let Some(i) = after(State::NeedsYou).or_else(|| after(State::Unseen)) else {
            return false;
        };
        self.cursor = i;
        self.go(Mode::Focus, n, now);
        true
    }

    /// Text an input method hands over: dictation, or a composed word. It goes where a
    /// typed key would go, as if typed: into the open line, or into the terminal in focus,
    /// with no Enter (decision 86). The window and the browser view both come here, so
    /// the rule is the same in both. Says where it goes; the caller types it.
    pub fn ime_commit(&mut self, text: &str) -> Typed {
        self.preedit = None;
        // Line breaks would submit; the user's Enter does that.
        let text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if text.is_empty() {
            return Typed::Nowhere;
        }
        if self.paste(&text) {
            return Typed::Line;
        }
        if self.mode != Mode::Focus || self.asking() {
            return Typed::Nowhere;
        }
        self.selection = None;
        Typed::Terminal(text)
    }

    /// What an input method is still putting together; empty when it stopped. Shown only
    /// at the cursor of a terminal in focus.
    pub fn ime_preedit(&mut self, text: &str) {
        let shown = self.mode == Mode::Focus && self.input.is_none();
        self.preedit = (shown && !text.is_empty()).then(|| text.to_string());
    }

    /// Pasted text goes into the open line, on one line. Returns false with no line open.
    pub fn paste(&mut self, text: &str) -> bool {
        let Some(input) = self.input.as_mut() else {
            return false;
        };
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        input.text.push_str(&text);
        input.pick = 0;
        true
    }

    /// One command while the line is open: it takes every key.
    fn typed(&mut self, cmd: Cmd, items: &[Item], now: u64) -> Effect {
        let Some(input) = self.input.as_mut() else {
            return Effect::None;
        };
        // The list of worktrees that could go: the arrows choose, Enter opens its plan.
        if input.worktrees {
            return self.worktrees_key(cmd);
        }
        // The line for the word that removes a worktree takes text, Enter and Escape only.
        if input.remove {
            match cmd {
                Cmd::Char(c) => input.text.push(c),
                Cmd::Erase => {
                    input.text.pop();
                }
                Cmd::Open => {
                    self.submitted = Some(std::mem::take(&mut input.text));
                    return Effect::ConfirmRemove;
                }
                Cmd::Cancel | Cmd::Toggle => {
                    self.input = None;
                    return Effect::CancelRemove;
                }
                Cmd::Up => self.scroll_removal(-1),
                Cmd::Down => self.scroll_removal(1),
                Cmd::Scroll(pages) => {
                    let page = self.removal_room.get().max(1) as i32;
                    self.scroll_removal(-pages * page)
                }
                _ => {}
            }
            return Effect::None;
        }
        match cmd {
            Cmd::Char(c) => {
                input.text.push(c);
                input.pick = 0;
            }
            Cmd::Erase => {
                input.text.pop();
                input.pick = 0;
            }
            Cmd::Up if input.parent => input.pick = input.pick.saturating_sub(1),
            Cmd::Down if input.parent => {
                let last = parent_picks(items, self.cursor, &input.text)
                    .len()
                    .clamp(1, 8)
                    - 1;
                input.pick = (input.pick + 1).min(last);
            }
            Cmd::Open if input.parent => {
                let picks = parent_picks(items, self.cursor, &input.text);
                let pick = input.pick.min(picks.len().saturating_sub(1));
                self.input = None;
                let chosen = match picks.get(pick) {
                    Some(Pick::Automatic) => Parent::Automatic,
                    Some(Pick::NoParent) => Parent::None,
                    Some(Pick::Group(i)) => Parent::Group(items[*i].group.key.clone()),
                    None => {
                        self.message = Some("nothing fits".into());
                        return Effect::None;
                    }
                };
                self.chosen_parent = Some(chosen);
                return Effect::Parent(self.cursor);
            }
            Cmd::Up if input.launch => input.pick = input.pick.saturating_sub(1),
            Cmd::Down if input.launch => {
                let last = launches(&self.launchers, here(items, self.cursor), &input.text)
                    .len()
                    .clamp(1, 8)
                    - 1;
                input.pick = (input.pick + 1).min(last);
            }
            Cmd::Open if input.launch => {
                let fits = launches(&self.launchers, here(items, self.cursor), &input.text);
                let Some((l, prompt)) = fits.get(input.pick.min(fits.len().saturating_sub(1)))
                else {
                    // The line stays: the link can be fixed.
                    self.message = Some("no launcher takes this link".into());
                    return Effect::None;
                };
                let at = input.at;
                self.submitted = Some(prompt.clone());
                self.submitted_model = l.model;
                self.input = None;
                return match at {
                    Some(i) => Effect::StartAt(i, true),
                    None => Effect::Start(true),
                };
            }
            // In the line for a new worktree, Shift+Tab picks where it comes off from.
            Cmd::Base if !input.find && !input.agent && !input.parent && !input.launch => {
                input.base = input.base.next()
            }
            // In the line for a new worktree, Tab (and the arrows) pick the model.
            Cmd::Up if !input.find => {
                input.model = (input.model + MODELS.len()) % (MODELS.len() + 1)
            }
            Cmd::Down if !input.find => input.model = (input.model + 1) % (MODELS.len() + 1),
            Cmd::Up => input.pick = input.pick.saturating_sub(1),
            Cmd::Down => {
                let last = find_all(items, &self.others, &input.text).len().clamp(1, 8) - 1;
                input.pick = (input.pick + 1).min(last);
            }
            Cmd::Cancel | Cmd::Toggle => self.input = None,
            Cmd::Open if input.find => {
                let found = find_all(items, &self.others, &input.text);
                let pick = input.pick.min(found.len().saturating_sub(1));
                self.input = None;
                match found.get(pick) {
                    Some(Found::Tile(i)) => self.land(*i, items, now),
                    Some(Found::Other(j)) => return Effect::BringIn(*j),
                    None => self.message = Some("nothing found".into()),
                }
            }
            Cmd::Open if input.agent => {
                let text = input.text.trim().to_string();
                let (model, chosen, at) = (input.model_name(), input.model, input.at);
                self.input = None;
                self.submitted = Some(text).filter(|t| !t.is_empty());
                self.submitted_model = model;
                self.last_model = chosen;
                return match at {
                    Some(i) => Effect::StartAt(i, true),
                    None => Effect::Start(true),
                };
            }
            Cmd::Open => {
                let text = input.text.trim().to_string();
                let (model, chosen, base) = (input.model_name(), input.model, input.base);
                self.input = None;
                if !text.is_empty() {
                    self.submitted = Some(text);
                    self.submitted_model = model;
                    self.submitted_base = base;
                    self.last_model = chosen;
                    return Effect::NewWork(self.cursor);
                }
            }
            _ => {}
        }
        Effect::None
    }

    /// Puts the cursor on a tile and shows it: zoomed in when it has a terminal.
    fn land(&mut self, i: usize, items: &[Item], now: u64) {
        self.cursor = i;
        let mode = match items[i].state {
            State::Dormant => Mode::Overview,
            _ => Mode::Focus,
        };
        if mode != self.mode {
            self.go(mode, items.len(), now);
        }
    }

    /// Carries out one command in a view of `w` x `h` pixels showing these tiles. In focus
    /// the keys belong to the terminal, so only the commands that work from anywhere do
    /// something there. What the command asks of the sessions' owner comes back as an
    /// effect.
    pub fn apply(&mut self, cmd: Cmd, items: &[Item], w: f32, h: f32, now: u64) -> Effect {
        let states: Vec<State> = items.iter().map(|i| i.state).collect();
        let n = states.len();
        self.message = None;
        // Anything but marking and copying moves on: what was marked may no longer be shown.
        if !matches!(cmd, Cmd::Select(..) | Cmd::Copy) {
            self.selection = None;
        }
        // The list of all keys is read, then any key closes it and does nothing else.
        if std::mem::take(&mut self.keys) {
            return Effect::None;
        }
        // The question whether to quit takes the next key, whatever it is.
        if self.confirm_quit.take().is_some() {
            return match cmd {
                Cmd::Yes => Effect::Quit,
                _ => Effect::None,
            };
        }
        // So does the question whether to close the selected terminal.
        if std::mem::take(&mut self.confirm_close) {
            return match cmd {
                Cmd::Yes if self.cursor < n => Effect::Close(self.cursor),
                _ => Effect::None,
            };
        }
        // And the number after `k`: a digit gives it, any other key gives none (#185).
        if std::mem::take(&mut self.numbering) {
            let digit = match cmd {
                Cmd::Jump(d) => u8::try_from(d).ok().filter(|d| *d <= 9),
                _ => None,
            };
            return match digit.filter(|_| self.cursor < n) {
                Some(d) => {
                    self.message = Some(numbered(items, self.cursor, d));
                    Effect::Number(self.cursor, d)
                }
                None => Effect::None,
            };
        }
        if self.input.is_some() {
            return self.typed(cmd, items, now);
        }
        self.cursor = self.cursor.min(n.saturating_sub(1));
        // A worktree nobody is in: starting something there puts it in the tile's place.
        let bare = n > 0 && states[self.cursor] == State::Dormant;
        // From anywhere: the commands that go somewhere.
        let same = |a: usize, b: usize| items[a].group.key == items[b].group.key;
        match cmd {
            // Nothing runs in an ended session any more, so there is nothing to ask. A
            // live one asks, on the board and in the terminal alike.
            Cmd::Close if n > 0 => {
                if matches!(states[self.cursor], State::Ended | State::Dormant) {
                    return Effect::Close(self.cursor);
                }
                self.confirm_close = true;
                return Effect::None;
            }
            Cmd::Next => {
                if !self.next_waiting(&states, now) && self.mode == Mode::Overview {
                    self.message = Some("nothing is waiting for you".into());
                }
                return Effect::None;
            }
            Cmd::Toggle => {
                let mode = match self.mode {
                    Mode::Focus => Mode::Overview,
                    Mode::Overview => Mode::Focus,
                };
                let mode = match states.get(self.cursor) {
                    Some(State::Dormant) => Mode::Overview,
                    _ => mode,
                };
                self.go(mode, n, now);
                return Effect::None;
            }
            Cmd::Beside => {
                // On the board: open the selected terminal with its worktree beside it.
                let open = self.mode == Mode::Overview;
                if open && states.get(self.cursor).is_none_or(|s| *s == State::Dormant) {
                    return Effect::None;
                }
                self.beside = open || !self.beside;
                if open {
                    self.go(Mode::Focus, n, now);
                }
                if self.beside && self.shown(items).len() < 2 {
                    self.message = Some("one terminal in this worktree: nothing beside it".into());
                }
                return Effect::None;
            }
            // Starting something and the thread: from the board and from a terminal alike.
            Cmd::New if bare => return Effect::StartAt(self.cursor, false),
            Cmd::New => return Effect::Start(false),
            // An agent: first its model (and, if wanted, its first prompt).
            Cmd::Agent => {
                self.input = Some(Input {
                    find: false,
                    parent: false,
                    agent: true,
                    launch: false,
                    remove: false,
                    worktrees: false,
                    at: bare.then_some(self.cursor),
                    text: String::new(),
                    pick: 0,
                    model: self.last_model,
                    base: Base::Here,
                });
                return Effect::None;
            }
            // An agent from a pasted link: the user's launchers say how.
            Cmd::Launch => {
                self.input = Some(Input {
                    find: false,
                    parent: false,
                    agent: false,
                    launch: true,
                    remove: false,
                    worktrees: false,
                    at: bare.then_some(self.cursor),
                    text: String::new(),
                    pick: 0,
                    model: 0,
                    base: Base::Here,
                });
                return Effect::None;
            }
            Cmd::Thread if n > 0 => return Effect::Thread(self.cursor),
            // Only on the board: `k` in a terminal is the program's.
            Cmd::Number if n > 0 && self.mode == Mode::Overview => {
                match bare {
                    true => self.message = Some(crate::board::NO_NUMBER_HERE.into()),
                    false => self.numbering = true,
                }
                return Effect::None;
            }
            Cmd::Pr if n > 0 => return Effect::Pr(self.cursor),
            Cmd::Find => {
                self.input = Some(Input {
                    find: true,
                    parent: false,
                    agent: false,
                    launch: false,
                    remove: false,
                    worktrees: false,
                    at: None,
                    text: String::new(),
                    pick: 0,
                    model: 0,
                    base: Base::Here,
                });
                return Effect::None;
            }
            Cmd::Parent => {
                match items.get(self.cursor).filter(|i| !i.group.key.is_empty()) {
                    Some(_) => {
                        self.input = Some(Input {
                            find: false,
                            parent: true,
                            agent: false,
                            launch: false,
                            remove: false,
                            worktrees: false,
                            at: None,
                            text: String::new(),
                            pick: 0,
                            model: 0,
                            base: Base::Here,
                        })
                    }
                    None => self.message = Some("not in a worktree".into()),
                }
                return Effect::None;
            }
            // Only on the board: a plan first, then the word.
            Cmd::Remove if n > 0 && self.mode == Mode::Overview => {
                self.input = Some(Input {
                    find: false,
                    parent: false,
                    agent: false,
                    launch: false,
                    remove: true,
                    worktrees: false,
                    at: None,
                    text: String::new(),
                    pick: 0,
                    model: 0,
                    base: Base::Here,
                });
                self.removal_top = 0;
                return Effect::Remove(self.cursor);
            }
            // Only on the board: the list, with the plan of step 1 behind each row.
            Cmd::Worktrees if self.mode == Mode::Overview => {
                self.input = Some(Input::worktrees());
                self.worktrees_pick = None;
                self.worktrees_folder = None;
                self.worktrees_top.set(0);
                return Effect::Worktrees;
            }
            Cmd::NewWork => {
                self.input = Some(Input {
                    find: false,
                    parent: false,
                    agent: false,
                    launch: false,
                    remove: false,
                    worktrees: false,
                    at: None,
                    text: String::new(),
                    pick: 0,
                    model: self.last_model,
                    base: Base::Here,
                });
                return Effect::None;
            }
            Cmd::Back => return Effect::Back,
            // The window splits before this is asked (`Control`); a browser view does not.
            Cmd::Split | Cmd::Across | Cmd::Alone => {
                self.message = Some("one view here: another browser tab is another".into());
                return Effect::None;
            }
            Cmd::Keys => {
                self.keys = true;
                return Effect::None;
            }
            Cmd::Meter => {
                self.meter_on = !self.meter_on;
                return Effect::Meter(self.meter_on);
            }
            Cmd::Sibling(step) if n > 0 => {
                // Along the lights, across worktrees, round and round.
                self.cursor = self.walk(step, items);
                return Effect::None;
            }
            Cmd::Work(step) if n > 0 => {
                let firsts: Vec<usize> = (0..n).filter(|i| *i == 0 || !same(*i, i - 1)).collect();
                let at = firsts.iter().rposition(|i| *i <= self.cursor).unwrap_or(0);
                let to = (at as i32 + step).rem_euclid(firsts.len() as i32) as usize;
                let i = self.pressing(firsts[to], items);
                if self.mode == Mode::Focus {
                    self.land(i, items, now);
                } else {
                    self.cursor = i;
                }
                return Effect::None;
            }
            // Once the user gave numbers, a digit goes to the terminal that has it, and
            // only there (#185).
            Cmd::Jump(number) if given(items) => {
                let digit = u8::try_from(number).ok();
                match items
                    .iter()
                    .position(|i| i.number.is_some() && i.number == digit)
                {
                    Some(i) => self.land(i, items, now),
                    // Said, so that a digit pressed in vain is not taken for a stuck key.
                    None => {
                        let how = match self.mode {
                            Mode::Overview => "k gives one",
                            _ => "k on the board gives one",
                        };
                        self.message = Some(format!("no terminal has {number}: {how}"));
                    }
                }
                return Effect::None;
            }
            Cmd::Jump(number) if n > 0 => {
                let firsts: Vec<usize> = (0..n).filter(|i| *i == 0 || !same(*i, i - 1)).collect();
                if let Some(first) = number.checked_sub(1).and_then(|g| firsts.get(g)) {
                    // Again while there: on to the next terminal of that worktree.
                    let there = same(self.cursor, *first) && self.mode == Mode::Focus;
                    let i = match there {
                        true => self.beside(1, items),
                        false => self.pressing(*first, items),
                    };
                    self.land(i, items, now);
                }
                return Effect::None;
            }
            _ => {}
        }
        // A click on an entry of the row of numbered terminals opens that one (#185).
        if let Cmd::Click(x, y) = cmd {
            if let Some(i) = self.row_hit(items, w, x, y) {
                self.land(i, items, now);
                return Effect::None;
            }
        }
        if self.mode == Mode::Focus && self.cursor < n {
            match cmd {
                // A click on another terminal beside this one makes it the one that types.
                Cmd::Click(x, y) => {
                    let shown = self.shown(items);
                    let at = self
                        .columns(w, h - self.foot_h(), shown.len())
                        .iter()
                        .position(|c| c.contains(x, y));
                    if let Some(k) = at {
                        self.cursor = shown[k];
                    }
                    return Effect::None;
                }
                Cmd::Select(r1, c1, r2, c2) => {
                    // In reading order, whichever way it was dragged.
                    let (a, b) = ((r1, c1), (r2, c2));
                    self.selection = Some((a.min(b), a.max(b)));
                    return Effect::None;
                }
                Cmd::Copy => return Effect::Copy(self.cursor, self.selection.take()),
                Cmd::Link(row, col) => return Effect::Link(self.cursor, row, col),
                Cmd::Scroll(pages) => return Effect::Scroll(self.cursor, pages),
                _ => {}
            }
        }
        if self.mode == Mode::Focus {
            return Effect::None;
        }
        if n == 0 {
            return Effect::None;
        }
        let cursor = self.cursor;
        let rects = self.plan(items, w, h).rects;
        // Up and down go to what stands wholly above or below: the nearest that way, and
        // of those the one most in line with this tile (tiles differ in size).
        let row = |down: bool| {
            let here = rects[cursor];
            let rows = (0..n).filter(|i| match down {
                true => rects[*i].y > here.y + here.h - 1.0,
                false => rects[*i].y + rects[*i].h < here.y + 1.0,
            });
            let near = |i: &usize| {
                let t = rects[*i];
                let dy = match down {
                    true => t.y - (here.y + here.h),
                    false => here.y - (t.y + t.h),
                };
                // How far apart sideways; nothing while one stands over the other.
                let off = (t.x - (here.x + here.w)).max(here.x - (t.x + t.w)).max(0.0);
                (dy * 4.0 + off * 4.0 + (t.x - here.x).abs() * 0.01) as i64
            };
            rows.min_by_key(near)
        };
        match cmd {
            Cmd::Left if cursor > 0 => self.cursor = cursor - 1,
            Cmd::Right if cursor + 1 < n => self.cursor = cursor + 1,
            Cmd::Up => self.cursor = row(false).unwrap_or(cursor),
            // The tile goes, and the selection with it.
            Cmd::Move(step) => {
                if let Some(to) = moved(items, cursor, step) {
                    self.cursor = to;
                    return Effect::Move(cursor, step);
                }
            }
            // The band goes; the selection stays on the tile, wherever it ends up (the
            // host's list says where).
            Cmd::MoveBand(step) if band_moves(items, cursor, step) => {
                return Effect::MoveBand(cursor, step);
            }
            Cmd::Down => self.cursor = row(true).unwrap_or(cursor),
            // A worktree without a terminal has nothing to zoom into: opening it starts a
            // shell there.
            Cmd::Open if bare => return Effect::StartAt(cursor, false),
            Cmd::Open => self.go(Mode::Focus, n, now),
            Cmd::Click(x, y) => {
                if let Some(i) = rects.iter().position(|t| t.contains(x, y)) {
                    self.cursor = i;
                    if states[i] == State::Dormant {
                        return Effect::StartAt(i, false);
                    }
                    self.go(Mode::Focus, n, now);
                }
            }
            _ => {}
        }
        Effect::None
    }

    /// The tile so many steps on along the lights, in the order the strip shows them,
    /// across worktrees and round and round. In focus only terminals count: a worktree
    /// without one has nothing to show there (decision 76).
    fn walk(&self, step: i32, items: &[Item]) -> usize {
        let focus = self.mode == Mode::Focus;
        let run: Vec<usize> = (0..items.len())
            .filter(|i| *i == self.cursor || !focus || items[*i].state != State::Dormant)
            .collect();
        let at = run.iter().position(|i| *i == self.cursor).unwrap_or(0);
        run[(at as i32 + step).rem_euclid(run.len() as i32) as usize]
    }

    /// The tile of a worktree to go to: the most pressing one, counted from its first.
    /// The terminal so many steps on inside the cursor's worktree, round and round.
    fn beside(&self, step: i32, items: &[Item]) -> usize {
        let key = &items[self.cursor].group.key;
        let run: Vec<usize> = (0..items.len())
            .filter(|i| items[*i].group.key == *key)
            .collect();
        let at = run.iter().position(|i| *i == self.cursor).unwrap_or(0);
        run[(at as i32 + step).rem_euclid(run.len() as i32) as usize]
    }

    fn pressing(&self, first: usize, items: &[Item]) -> usize {
        let run =
            (first..items.len()).take_while(|i| items[*i].group.key == items[first].group.key);
        let run: Vec<usize> = run.collect();
        URGENCY
            .into_iter()
            .find_map(|want| run.iter().copied().find(|i| items[*i].state == want))
            .unwrap_or(first)
    }
}

/// The tiles a few typed words fit: every word must be in the title, the worktree's name
/// or its branch.
pub fn find(items: &[Item], text: &str) -> Vec<usize> {
    let words = words(text);
    let fits = |item: &Item| {
        let branch = item.group.branch.as_deref().unwrap_or("");
        fits(
            &words,
            &format!("{} {} {branch}", item.title, item.group.name),
        )
    };
    (0..items.len()).filter(|i| fits(&items[*i])).collect()
}

/// What the parent picker offers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Automatic,
    NoParent,
    /// The group of the tile at this index (its first).
    Group(usize),
}

/// What the worktree of the tile at `cursor` may stand under, fitting a few typed words:
/// remora's own rules, the top, or any other group but those that stand under it.
pub fn parent_picks(items: &[Item], cursor: usize, text: &str) -> Vec<Pick> {
    let Some(me) = items
        .get(cursor)
        .map(|i| &i.group)
        .filter(|g| !g.key.is_empty())
    else {
        return Vec::new();
    };
    // The groups in board order, each once: (first tile, depth).
    let mut groups: Vec<(usize, u8)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let key = &item.group.key;
        if !key.is_empty() && !groups.iter().any(|(g, _)| items[*g].group.key == *key) {
            groups.push((i, item.group.depth));
        }
    }
    let at = groups
        .iter()
        .position(|(g, _)| items[*g].group.key == me.key);
    // Itself and what stands under it: the groups that follow it, deeper.
    let skip: Vec<usize> = match at {
        Some(at) => std::iter::once(at)
            .chain((at + 1..groups.len()).take_while(|j| groups[*j].1 > me.depth))
            .collect(),
        None => Vec::new(),
    };
    let words = words(text);
    let mut picks = Vec::new();
    if fits(&words, "automatic") {
        picks.push(Pick::Automatic);
    }
    if fits(&words, "no parent") {
        picks.push(Pick::NoParent);
    }
    for (j, (first, _)) in groups.iter().enumerate() {
        let group = &items[*first].group;
        let hay = format!("{} {}", group.name, group.branch.as_deref().unwrap_or(""));
        if !skip.contains(&j) && fits(&words, &hay) {
            picks.push(Pick::Group(*first));
        }
    }
    picks
}

/// What find offers: a tile on the board, or a worktree that is not on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Found {
    Tile(usize),
    Other(usize),
}

/// The tiles a few typed words fit, then the worktrees off the board they fit (by
/// folder or branch). Those only once something is typed: there may be hundreds.
pub fn find_all(items: &[Item], others: &[Other], text: &str) -> Vec<Found> {
    let mut found: Vec<Found> = find(items, text).into_iter().map(Found::Tile).collect();
    let words = words(text);
    if !words.is_empty() {
        found.extend(
            (0..others.len())
                .filter(|j| {
                    let o = &others[*j];
                    let branch = o.branch.as_deref().unwrap_or("");
                    fits(&words, &format!("{} {branch}", o.name))
                })
                .map(Found::Other),
        );
    }
    found
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_lowercase).collect()
}

fn fits(words: &[String], hay: &str) -> bool {
    let hay = hay.to_lowercase();
    words.iter().all(|word| hay.contains(word.as_str()))
}

/// The most terminals side by side: more would be too narrow to read.
const BESIDE_MAX: usize = 3;
/// The most views a window splits into (`d`).
pub const VIEWS_MAX: usize = 3;

/// A prompt in lines of at most `cols` characters, nothing left out: its own line breaks
/// kept, other control characters shown as spaces.
fn wrap_whole(text: &str, cols: usize) -> Vec<String> {
    let cols = cols.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let chars: Vec<char> = line
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if chars.is_empty() {
            out.push(String::new());
        }
        out.extend(chars.chunks(cols).map(|c| c.iter().collect::<String>()));
    }
    out
}

/// A sentence in lines of at most `cols` characters, broken between words; a word
/// longer than a line is cut.
fn wrap_words(text: &str, cols: usize) -> Vec<String> {
    let cols = cols.max(1);
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let fits = line.chars().count() + 1 + word.chars().count() <= cols;
        if !line.is_empty() && !fits {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        while line.chars().count() > cols {
            let rest: String = line.chars().skip(cols).collect();
            out.push(line.chars().take(cols).collect());
            line = rest;
        }
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out
}

/// The height of the board's header line, before scaling.
const HEADER_H: f32 = 44.0;

/// The fewest characters of a name the row shows: shorter, it shows none.
const ROW_NAME_LEAST: usize = 4;

/// One entry of the row of numbered terminals: its number, where the terminal is in the
/// list, its left and right edge, the width of the number's box, and the name as shown.
pub(crate) struct RowEntry {
    pub(crate) number: u8,
    pub(crate) index: usize,
    pub(crate) from: f32,
    pub(crate) to: f32,
    box_w: f32,
    name: String,
}

/// The numbered terminals in the order of their numbers, with where each is in the list.
fn numbered_order(items: &[Item]) -> Vec<(u8, usize)> {
    let mut order: Vec<(u8, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| Some((item.number?, i)))
        .collect();
    order.sort();
    order
}

/// How many characters of each name fit when together they may take `room`: the longest
/// are cut first, all to one length, so short names stay whole. None when even `least`
/// each would not fit (and a name shorter than that stays as it is).
pub fn fit_names(lens: &[usize], room: usize, least: usize) -> Option<Vec<usize>> {
    let take = |cap: usize| lens.iter().map(|l| (*l).min(cap)).collect::<Vec<_>>();
    let longest = lens.iter().copied().max().unwrap_or(0);
    (least..=longest.max(least))
        .rev()
        .map(take)
        .find(|fit| fit.iter().sum::<usize>() <= room)
}

/// True once the user gave a terminal a number: then only given numbers count, and the
/// headings show no counted ones (#185).
fn given(items: &[Item]) -> bool {
    items.iter().any(|i| i.number.is_some())
}

/// What the line says once the terminal at `i` is given `number` (#185), told from the
/// list before: so the window and the browser view say the same.
fn numbered(items: &[Item], i: usize, number: u8) -> String {
    let title = |i: &Item| format!("\"{}\"", clip(&i.title, 30));
    let here = &items[i];
    if here.number == Some(number) {
        return format!("{} has no number now", title(here));
    }
    let mut said = format!("{number} is {} now", title(here));
    if let Some(from) = items.iter().find(|o| o.number == Some(number)) {
        said += &format!(", no longer {}", title(from));
    }
    // Only a shell or an agent whose program runs is started again, and its number
    // with it.
    if !here.comes_back {
        said += ", until remora restarts";
    }
    said
}

/// The group key of the item at `cursor`, whose repository's launchers count.
fn here(items: &[Item], cursor: usize) -> Option<&str> {
    items.get(cursor).map(|i| i.group.key.as_str())
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_folder_the_list_is_narrowed_to_stays_as_more_are_read() {
        use crate::board::{WorktreeRow, WorktreesView};
        let row = |name: &str, under: &str| WorktreeRow {
            path: format!("/home/me/{under}/{name}"),
            name: name.into(),
            under: under.into(),
            ..WorktreeRow::default()
        };
        let view = |rows: Vec<WorktreeRow>| WorktreesView {
            rows,
            ..WorktreesView::default()
        };
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.worktrees = Some(view(vec![row("a", "shop/.claude"), row("b", "~/src/wt")]));
        ui.worktrees_key(Cmd::Base);
        ui.worktrees_key(Cmd::Base);
        assert_eq!(ui.worktrees_folder.as_deref(), Some("~/src/wt"));
        // Another repository's folder is read, sorting before it: the list stays narrowed.
        ui.worktrees = Some(view(vec![
            row("a", "shop/.claude"),
            row("c", "~/src/ash"),
            row("b", "~/src/wt"),
        ]));
        let names: Vec<&str> = ui
            .shown_worktrees()
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["b"]);
        // On from it, then all again.
        ui.worktrees_key(Cmd::Base);
        assert_eq!(ui.worktrees_folder, None);
        assert_eq!(ui.shown_worktrees().len(), 3);
    }
    use super::*;
    use crate::board::Group;

    /// The terminal font's cells at 100 px and at a title's 12 px, as Hack has them.
    fn cells() -> (Metrics, Metrics) {
        let at = |px: f32| Metrics {
            cw: 0.602 * px,
            ch: 1.164 * px,
            ascent: (0.93 * px).round(),
        };
        (at(100.0), at(12.0))
    }

    #[test]
    fn what_a_tile_shows_of_its_terminal_stays_inside_it() {
        let (unit, label) = cells();
        for scale in [1.0, 2.0] {
            let ui = Ui::new(Mode::Overview, scale);
            let label = Metrics {
                cw: label.cw * scale,
                ch: label.ch * scale,
                ..label
            };
            for grid in [(280, 85), (199, 78), (80, 24), (2, 1)] {
                for aw in (0..60).map(|i| i as f32 * 13.0) {
                    for ah in (0..40).map(|i| i as f32 * 11.0) {
                        for may_tail in [true, false] {
                            let body = ui.body(unit, label, grid, (aw, ah), 15.0, may_tail);
                            let (w, h) = match body {
                                Body::Miniature(px) => {
                                    assert!(px >= MINIATURE_PX, "{body:?}");
                                    let (w, h) = (unit.cw * px / 100.0, unit.ch * px / 100.0);
                                    (w * grid.0 as f32, h * grid.1 as f32)
                                }
                                Body::Lines(across, down) => {
                                    (label.cw * across as f32, label.ch * down as f32)
                                }
                                Body::Nothing => (0.0, 0.0),
                            };
                            assert!(
                                w <= aw + 0.01 && h <= ah + 0.01,
                                "{body:?} is {w}x{h} in {aw}x{ah} for {grid:?} at {scale}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_tile_too_small_for_lines_or_a_miniature_shows_only_its_title() {
        let (unit, label) = cells();
        let ui = Ui::new(Mode::Overview, 1.0);
        // The small tile beside another on a board of 36 worktrees, a grid of 280x85.
        let small = (78.0, 30.0);
        assert_eq!(
            ui.body(unit, label, (280, 85), small, 15.0, true),
            Body::Nothing
        );
        assert_eq!(
            ui.body(unit, label, (280, 85), small, 15.0, false),
            Body::Nothing
        );
        // Its neighbour has room for the last lines; a monitor there stays a miniature.
        let large = (180.0, 110.0);
        let lines = ui.body(unit, label, (280, 85), large, 15.0, true);
        assert!(matches!(lines, Body::Lines(24, 7)), "{lines:?}");
        let (wide, tall) = (400.0, 240.0);
        let mini = ui.body(unit, label, (80, 24), (wide, tall), 15.0, false);
        assert!(matches!(mini, Body::Miniature(px) if px >= 8.0), "{mini:?}");
    }

    #[test]
    fn a_sentence_wraps_between_words_and_keeps_every_word() {
        let text = "remora refused this view: an old link, or not the address";
        let lines = wrap_words(text, 20);
        assert!(lines.iter().all(|l| l.chars().count() <= 20), "{lines:?}");
        assert_eq!(lines.join(" "), text);
        assert_eq!(lines[0], "remora refused this");
        assert_eq!(wrap_words("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap_words("", 4), [""]);
    }

    #[test]
    fn a_worktree_sums_its_agents_and_says_when_the_sum_is_a_floor() {
        let shell = None;
        assert_eq!(group_cost([shell].into_iter()), None);
        let known = [Some(Some(1_500_000)), Some(Some(250_000)), shell];
        assert_eq!(group_cost(known.into_iter()).as_deref(), Some("~$1.75"));
        let unknown = [Some(Some(1_500_000)), Some(None)];
        assert_eq!(group_cost(unknown.into_iter()).as_deref(), Some("~$1.50+"));
        assert_eq!(group_cost([Some(None)].into_iter()), None, "nothing known");
    }

    #[test]
    fn a_tile_shows_the_last_lines_once_its_miniature_is_too_small_to_read() {
        let m = |s: f32| Metrics {
            cw: 7.0 * s,
            ch: 14.0 * s,
            ascent: 10.0 * s,
        };
        let ui = Ui::new(Mode::Overview, 1.0);
        assert_eq!(ui.last_lines(&m(1.0), 3.0, 334.0, 254.0), Some((47, 18)));
        // Large enough to read: the miniature, which shows all of the terminal.
        assert_eq!(ui.last_lines(&m(1.0), READABLE_PX, 334.0, 254.0), None);
        // Too small for a sentence either way.
        assert_eq!(ui.last_lines(&m(1.0), 1.0, 70.0, 254.0), None);
        assert_eq!(ui.last_lines(&m(1.0), 1.0, 334.0, 30.0), None);
        // Twice the pixels per point: the same choice.
        let ui = Ui::new(Mode::Overview, 2.0);
        assert_eq!(ui.last_lines(&m(2.0), 6.0, 668.0, 508.0), Some((47, 18)));
        assert_eq!(ui.last_lines(&m(2.0), 18.0, 668.0, 508.0), None);
    }

    /// Tiles in board order: (worktree name, depth, terminals; 0 for none).
    fn board(spec: &[(&str, u8, usize)]) -> Vec<Item> {
        let mut items = Vec::new();
        for (name, depth, tiles) in spec {
            let group = Group {
                key: format!("/src/{name}"),
                name: name.to_string(),
                branch: Some(format!("feat/{name}")),
                depth: *depth,
            };
            let (state, count) = match tiles {
                0 => (State::Dormant, 1),
                n => (State::Idle, *n),
            };
            for _ in 0..count {
                items.push(Item {
                    state,
                    title: "shell".into(),
                    group: group.clone(),
                    thread: false,
                    number: None,
                    comes_back: true,
                });
            }
        }
        items
    }

    const NESTED: [(&str, u8, usize); 11] = [
        ("shop", 0, 1),
        ("api", 1, 1),
        ("web", 1, 2),
        ("alpha", 0, 1),
        ("beta", 1, 1),
        ("gamma", 2, 1),
        ("delta", 3, 1),
        ("epsilon", 4, 0),
        ("docs", 0, 1),
        ("notes", 0, 0),
        ("release", 0, 0),
    ];

    #[test]
    fn the_lights_mark_this_terminal_and_its_worktree_without_hue() {
        // shop: 1, api: 1, web: 2 (the second in focus), docs: 1.
        let mut items = board(&[("shop", 0, 1), ("api", 1, 1), ("web", 1, 2), ("docs", 0, 1)]);
        items[3].state = State::NeedsYou;
        let row = Lights::new(&items, 3, &[0]);
        let text = |range: std::ops::Range<usize>| -> String {
            row.pieces[range].iter().map(|(t, _)| *t).collect()
        };
        // Every terminal keeps the light of its state, the one in focus too: "here" is
        // not said in the colour or the shape that says the state.
        let lights: Vec<_> = row
            .pieces
            .iter()
            .filter(|(t, _)| !t.trim().is_empty())
            .collect();
        assert_eq!(lights.len(), 5);
        assert_eq!(row.pieces[row.here], (mark(State::NeedsYou), NEED));
        // The band spans web's two lights with a space each side, and nothing else.
        assert_eq!(text(row.band.0..row.band.1), " \u{25cf} \u{25cf} ");
        assert!(row.band.0 < row.here && row.here < row.band.1);
        // The same width as before the band, so the strip lays out as it did.
        assert_eq!(text(0..row.pieces.len()).chars().count(), 19);
        // Shop is open in another view of the window: its light is marked, nothing else.
        assert_eq!(row.open.len(), 1);
        assert_eq!(
            row.pieces[row.open[0]],
            (mark(State::Idle), light(State::Idle))
        );
        assert_eq!(text(0..row.open[0]), "");
    }

    #[test]
    fn a_heading_names_the_worktree_it_stands_under() {
        let items = board(&NESTED);
        let parents = parent_names(&items);
        let of = |name: &str| {
            let i = items.iter().position(|i| i.group.name == name).unwrap();
            parents[i].clone()
        };
        assert_eq!(of("shop"), None);
        assert_eq!(of("api").as_deref(), Some("shop"));
        assert_eq!(
            of("web").as_deref(),
            Some("shop"),
            "a second child, not a grandchild"
        );
        assert_eq!(
            of("gamma").as_deref(),
            Some("beta"),
            "depth 2 names its parent"
        );
        // Three levels down and deeper too: the direct parent, never the root.
        assert_eq!(of("delta").as_deref(), Some("gamma"));
        assert_eq!(of("epsilon").as_deref(), Some("delta"));
        assert_eq!(
            full_name("epsilon", of("epsilon").as_deref()),
            "delta \u{203a} epsilon"
        );
        assert_eq!(of("docs"), None);
        assert_eq!(full_name("gamma", Some("beta")), "beta \u{203a} gamma");
    }

    #[test]
    fn a_family_never_shares_a_line_with_another() {
        let items = board(&NESTED);
        let ui = Ui::new(Mode::Overview, 1.0);
        // The family of each worktree: the one at the top it comes under.
        let mut top = String::new();
        let family: Vec<(String, bool)> = items
            .iter()
            .map(|i| {
                if i.group.depth == 0 {
                    top = i.group.name.clone();
                }
                let children = items
                    .iter()
                    .any(|j| j.group.depth > 0 && j.group.key != i.group.key)
                    && NESTED
                        .iter()
                        .skip_while(|(n, _, _)| *n != top)
                        .skip(1)
                        .take_while(|(_, d, _)| *d > 0)
                        .count()
                        > 0;
                (top.clone(), children)
            })
            .collect();
        for (w, h) in [
            (1280.0, 800.0),
            (900.0, 700.0),
            (1900.0, 1000.0),
            (640.0, 900.0),
        ] {
            let plan = ui.plan(&items, w, h);
            for (a, (fa, _, ha)) in plan.heads.iter().enumerate() {
                for (fb, _, hb) in plan.heads.iter().skip(a + 1) {
                    let (one, two) = (&family[*fa], &family[*fb]);
                    let same_line = (ha.y - hb.y).abs() < 1.0;
                    if same_line && one.0 != two.0 {
                        assert!(
                            !one.1 && !two.1,
                            "{w}x{h}: {} and {} share a line",
                            items[*fa].group.name,
                            items[*fb].group.name
                        );
                    }
                }
            }
            // One band per family with children, around all of it.
            assert_eq!(plan.bands.len(), 2, "{w}x{h}");
            for (first, len, head) in &plan.heads {
                let fam = &family[*first];
                let inside = plan.bands.iter().any(|b| {
                    b.contains(head.x + 1.0, head.y + 1.0)
                        && plan.rects[*first..first + len]
                            .iter()
                            .all(|r| b.contains(r.x + 1.0, r.y + 1.0))
                });
                assert_eq!(inside, fam.1, "{w}x{h}: {}", items[*first].group.name);
            }
        }
    }

    #[test]
    fn a_block_puts_the_others_beside_the_lead_then_below() {
        // Alone: the lead and nothing else.
        let b = Block::new(1, 8);
        assert_eq!((b.across, b.side, b.below), (2, 0, 0));
        assert_eq!(b.cell(0), (0, 0, 2));
        // Three others: two rows beside the lead, filled along the top first.
        let b = Block::new(4, 8);
        assert_eq!((b.across, b.side, b.below), (4, 2, 0));
        assert_eq!(
            [b.cell(1), b.cell(2), b.cell(3)],
            [(2, 0, 1), (3, 0, 1), (2, 1, 1)]
        );
        // A line three tiles wide: one column beside, the rest in whole rows below.
        let b = Block::new(6, 3);
        assert_eq!((b.across, b.side, b.below), (3, 1, 1));
        assert_eq!(b.cell(2), (2, 1, 1));
        assert_eq!([b.cell(3), b.cell(5)], [(0, 2, 1), (2, 2, 1)]);
        // No room beside the lead: all of them below.
        let b = Block::new(4, 2);
        assert_eq!((b.across, b.side, b.below), (2, 0, 2));
        assert_eq!([b.cell(1), b.cell(3)], [(0, 2, 1), (0, 3, 1)]);
    }

    #[test]
    fn the_first_terminal_of_a_worktree_is_the_large_one() {
        let spec = [
            ("shop", 0, 1),
            ("cart", 0, 2),
            ("search", 0, 3),
            ("login", 0, 5),
            ("notes", 0, 0),
            ("mail", 0, 1),
            ("export", 0, 9),
        ];
        let items = board(&spec);
        let ui = Ui::new(Mode::Overview, 1.0);
        for (w, h) in [
            (1280.0, 800.0),
            (1600.0, 900.0),
            (900.0, 700.0),
            (640.0, 900.0),
            (3360.0, 1440.0),
        ] {
            let plan = ui.plan(&items, w, h);
            let lead = plan.rects[0];
            for (first, len, head) in &plan.heads {
                if items[*first].state == State::Dormant {
                    continue;
                }
                let name = &items[*first].group.name;
                // Every lead is the same size, whatever stands beside it.
                let one = plan.rects[*first];
                assert_eq!((one.w, one.h), (lead.w, lead.h), "{w}x{h}: {name}");
                assert!(one.y > head.y, "{w}x{h}: {name} under its heading");
                for r in &plan.rects[first + 1..first + len] {
                    assert!(r.w * 2.0 <= one.w && r.h * 2.0 <= one.h, "{w}x{h}: {name}");
                    assert!(r.w > 0.0 && r.h > 0.0);
                }
            }
            // No tile on another, and at these sizes all of them in the window.
            let live: Vec<Rect> = (0..items.len())
                .filter(|i| items[*i].state != State::Dormant)
                .map(|i| plan.rects[i])
                .collect();
            for (a, one) in live.iter().enumerate() {
                assert!(one.x >= 0.0 && one.x + one.w <= w, "{w}x{h}: tile {a}");
                assert!(one.y + one.h <= h, "{w}x{h}: tile {a}");
                for two in &live[a + 1..] {
                    let apart = one.x + one.w <= two.x
                        || two.x + two.w <= one.x
                        || one.y + one.h <= two.y
                        || two.y + two.h <= one.y;
                    assert!(apart, "{w}x{h}: {one:?} on {two:?}");
                }
            }
        }
    }

    #[test]
    fn a_board_of_single_terminals_keeps_its_tiles_up_to_half_the_window() {
        let ui = Ui::new(Mode::Overview, 1.0);
        let plan = ui.plan(&board(&[("shop", 0, 1)]), 1280.0, 800.0);
        assert!(
            (plan.rects[0].w - 640.0).abs() <= 2.0,
            "{:?}",
            plan.rects[0]
        );
    }

    #[test]
    fn up_and_down_go_to_what_stands_over_and_under_a_tile() {
        // Two lines: cart (lead and two small ones, one over the other) and search over
        // mail and login.
        let items = board(&[
            ("cart", 0, 3),
            ("search", 0, 1),
            ("mail", 0, 2),
            ("login", 0, 1),
        ]);
        let (w, h) = (1280.0, 800.0);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        let rects = ui.plan(&items, w, h).rects;
        assert!(rects[4].y > rects[0].y + rects[0].h, "two lines: {rects:?}");
        assert!(rects[2].y > rects[1].y && rects[2].x == rects[1].x);
        let mut go = |from: usize, cmd: Cmd| {
            ui.cursor = from;
            ui.apply(cmd, &items, w, h, 0);
            ui.cursor
        };
        // From the lead down: the next line, not the small tile lower in its own block.
        assert_eq!(go(0, Cmd::Down), 4);
        assert_eq!(go(4, Cmd::Up), 0);
        // Between the two small tiles, then on to the line below.
        assert_eq!(go(1, Cmd::Down), 2);
        assert_eq!(go(2, Cmd::Up), 1);
        let under = go(2, Cmd::Down);
        assert!(under >= 4, "left its block: {under}");
        // Nothing above the top line, nothing under the last.
        assert_eq!(go(1, Cmd::Up), 1);
        assert_eq!(go(4, Cmd::Down), 4);
    }

    #[test]
    fn a_terminal_moves_only_among_the_terminals_of_its_worktree() {
        // shop: 1, billing: 3, notes: none, docs: 1.
        let items = board(&[
            ("shop", 0, 1),
            ("billing", 0, 3),
            ("notes", 0, 0),
            ("docs", 0, 1),
        ]);
        assert_eq!(moved(&items, 2, -1), Some(1));
        assert_eq!(moved(&items, 2, 1), Some(3));
        assert_eq!(moved(&items, 1, -1), None, "not into shop");
        assert_eq!(moved(&items, 3, 1), None, "not past the last");
        assert_eq!(moved(&items, 0, 1), None, "alone in its worktree");
        assert_eq!(moved(&items, 4, -1), None, "a tile without a terminal");
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.cursor = 3;
        let effect = ui.apply(Cmd::Move(-1), &items, 1200.0, 800.0, 0);
        assert_eq!((effect, ui.cursor), (Effect::Move(3, -1), 2));
        // The line names the keys only where they do something.
        assert!(keys_of(&ui.bottom(&items).hints).contains(&"shift+left/right"));
        ui.cursor = 0;
        assert!(!keys_of(&ui.bottom(&items).hints).contains(&"shift+left/right"));
        // Shift makes an arrow move the tile; without it the selection.
        use crate::keys::overview_cmd;
        use winit::keyboard::{Key, NamedKey};
        let left = Key::Named(NamedKey::ArrowLeft);
        assert_eq!(overview_cmd(&left, true), Cmd::Move(-1));
        assert_eq!(overview_cmd(&left, false), Cmd::Left);
        assert_eq!(
            overview_cmd(&Key::Named(NamedKey::ArrowRight), true),
            Cmd::Move(1)
        );
    }

    #[test]
    fn shift_up_and_down_move_a_band_only_where_there_is_a_place_to_go() {
        let items = board(&[("shop", 0, 2), ("shop-auth", 1, 1), ("billing", 0, 0)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        // The band goes; where the tile ends up is the host's to say.
        ui.cursor = 3;
        let effect = ui.apply(Cmd::MoveBand(-1), &items, 1200.0, 800.0, 0);
        assert_eq!((effect, ui.cursor), (Effect::MoveBand(3, -1), 3));
        assert_eq!(
            ui.apply(Cmd::MoveBand(1), &items, 1200.0, 800.0, 0),
            Effect::None,
            "the last band"
        );
        // A worktree alone under its parent has nowhere to go, and is not offered it.
        ui.cursor = 2;
        assert_eq!(
            ui.apply(Cmd::MoveBand(-1), &items, 1200.0, 800.0, 0),
            Effect::None
        );
        assert!(!keys_of(&ui.bottom(&items).hints).contains(&"shift+up/down"));
        // A worktree without a terminal moves too.
        ui.cursor = 3;
        assert!(keys_of(&ui.bottom(&items).hints).contains(&"shift+up/down"));
        ui.cursor = 0;
        assert!(keys_of(&ui.bottom(&items).hints).contains(&"shift+up/down"));
        // Shift makes up and down move the band; without it the selection.
        use crate::keys::overview_cmd;
        use winit::keyboard::{Key, NamedKey};
        let up = Key::Named(NamedKey::ArrowUp);
        assert_eq!(overview_cmd(&up, true), Cmd::MoveBand(-1));
        assert_eq!(overview_cmd(&up, false), Cmd::Up);
        let down = Key::Named(NamedKey::ArrowDown);
        assert_eq!(overview_cmd(&down, true), Cmd::MoveBand(1));
    }

    #[test]
    fn on_a_narrow_tile_the_label_gives_way_to_the_title() {
        let label = "working \u{b7} Edit \u{b7} ~$1.20";
        // Room for all of it.
        assert_eq!(tile_label(label, 20, 40, false), label);
        // Pieces go from the end.
        assert_eq!(tile_label(label, 20, 26, false), "working \u{b7} Edit");
        assert_eq!(tile_label(label, 20, 18, false), "working");
        // Not even the state fits beside eight letters of title: the light says it.
        assert_eq!(tile_label(label, 20, 12, false), "");
        // A short title needs less.
        assert_eq!(tile_label("idle", 5, 11, false), "idle");
        // Why it needs you stays, cut if it must be.
        assert_eq!(
            tile_label("permission: Bash", 20, 12, true),
            "permission:\u{2026}"
        );
        assert_eq!(tile_label("question", 20, 12, true), "question");
    }

    #[test]
    fn a_wide_window_leaves_no_empty_column() {
        // A chain of worktrees on an ultrawide screen: three blocks fit on a line once the
        // space between blocks is counted, so no fourth of the width stays empty.
        let chain = [
            ("one", 0, 1),
            ("two", 1, 1),
            ("three", 2, 1),
            ("four", 3, 1),
            ("five", 4, 1),
            ("six", 5, 2),
        ];
        let items = board(&chain);
        let ui = Ui::new(Mode::Overview, 1.0);
        let (w, h) = (3360.0, 1440.0);
        let plan = ui.plan(&items, w, h);
        let right = plan.rects.iter().map(|r| r.x + r.w).fold(0.0, f32::max);
        let bottom = plan.rects.iter().map(|r| r.y + r.h).fold(0.0, f32::max);
        assert!(bottom <= h, "everything in sight: {bottom}");
        assert!(
            right > w * 0.85 || bottom > h * 0.85,
            "fills the window one way: right {right}, bottom {bottom}"
        );
    }

    #[test]
    fn side_by_side_shows_the_worktrees_terminals_and_follows_the_selected_one() {
        // shop: one terminal; billing: four; docs: a tile without a terminal.
        let items = board(&[("shop", 0, 1), ("billing", 0, 4), ("docs", 0, 0)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.cursor = 2;
        ui.beside = true;
        assert_eq!(ui.shown(&items), [2], "only in focus");
        ui.mode = Mode::Focus;
        assert_eq!(
            ui.shown(&items),
            [1, 2, 3],
            "at most three, the selected one among them"
        );
        ui.cursor = 4;
        assert_eq!(ui.shown(&items), [2, 3, 4]);
        ui.cursor = 0;
        assert_eq!(ui.shown(&items), [0], "alone in its worktree");
        ui.beside = false;
        ui.cursor = 2;
        assert_eq!(ui.shown(&items), [2], "off: only the selected one");

        // The columns fill the window with a gap between them.
        let cols = ui.columns(1200.0, 800.0, 3);
        assert_eq!(cols.len(), 3);
        assert!(cols[2].x + cols[2].w <= 1200.0 && cols[2].x + cols[2].w > 1190.0);
        assert!(cols[0].x + cols[0].w < cols[1].x, "a gap");
        assert!(cols.iter().all(|c| c.h == 800.0));
    }

    #[test]
    fn a_click_side_by_side_on_a_dormant_tile_keeps_it() {
        // docs (5) is a tile without a terminal: dormant, and alone in its worktree.
        let items = board(&[("shop", 0, 1), ("billing", 0, 4), ("docs", 0, 0)]);
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.beside = true;
        ui.cursor = 5;
        assert_eq!(ui.shown(&items), [5], "the selected one is always shown");
        ui.apply(Cmd::Click(10.0, 10.0), &items, 1200.0, 800.0, 0);
        assert_eq!(ui.cursor, 5);
    }

    #[test]
    fn a_click_beside_makes_that_terminal_the_one_that_types() {
        let items = board(&[("billing", 0, 2)]);
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.beside = true;
        ui.cursor = 0;
        assert_eq!(
            ui.apply(Cmd::Click(900.0, 400.0), &items, 1200.0, 800.0, 0),
            Effect::None
        );
        assert_eq!(ui.cursor, 1);
        assert_eq!(ui.mode, Mode::Focus);
        ui.apply(Cmd::Beside, &items, 1200.0, 800.0, 0);
        assert!(!ui.beside, "the same key again: one terminal");
        let alone = board(&[("shop", 0, 1)]);
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.apply(Cmd::Beside, &alone, 1200.0, 800.0, 0);
        assert!(ui.message.as_deref().unwrap().contains("nothing beside it"));
    }

    #[test]
    fn a_prompt_is_wrapped_whole_never_clipped() {
        let prompt = "/review https://chat.example.com/t/C1/p2\nthen tell me\tall";
        let lines = wrap_whole(prompt, 10);
        assert_eq!(
            lines.concat().replace(' ', ""),
            prompt.replace(['\n', '\t', ' '], "")
        );
        assert!(lines.iter().all(|l| l.chars().count() <= 10), "{lines:?}");
        assert_eq!(lines[lines.len() - 2..], ["then tell ", "me all"]);
    }

    #[test]
    fn the_parent_gives_way_before_the_name_and_down_to_a_stub_before_the_branch() {
        // Plenty of room: all of it.
        let (parent, name, rest) = heading_fit(40, "gamma", Some("beta"), 11);
        assert_eq!(
            (parent.as_deref(), name.as_str(), rest),
            (Some("beta"), "gamma", true)
        );
        // Short: the parent is clipped first, the branch stays.
        let (parent, _, rest) = heading_fit(30, "gamma", Some("a-long-parent-name"), 11);
        assert_eq!((parent.as_deref(), rest), (Some("a-long-p\u{2026}"), true));
        // Shorter: below a readable stub the branch goes, and the parent keeps its room.
        let (parent, _, rest) = heading_fit(20, "gamma", Some("a-long-parent-name"), 11);
        assert_eq!(
            (parent.as_deref(), rest),
            (Some("a-long-pa\u{2026}"), false)
        );
        // Very short: the name stays whole, the parent shrinks to nothing.
        let (parent, name, _) = heading_fit(7, "gamma", Some("a-long-parent-name"), 11);
        assert_eq!((parent, name.as_str()), (None, "gamma"));
        // Never room for the name: the name is what is clipped, after the parent is gone.
        let (parent, name, _) = heading_fit(4, "gamma", Some("beta"), 0);
        assert_eq!((parent, name.as_str()), (None, "gam\u{2026}"));
    }

    fn keys_of(hints: &[Hint]) -> Vec<&str> {
        hints.iter().map(|h| h.key.as_str()).collect()
    }

    #[test]
    fn the_keys_of_a_split_window_show_in_the_window_and_the_other_views_name_only_g() {
        let items = board(&[("shop", 0, 1), ("billing", 0, 2)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        let keys = keys_of(&ui.board_keys(&items, false)).join(" ");
        assert!(keys.contains(" d ") && !keys.contains(" g ") && !keys.contains(" z "));
        ui.views = 2;
        let keys = keys_of(&ui.board_keys(&items, false)).join(" ");
        assert!(keys.contains(" d ") && keys.contains(" g ") && keys.contains(" z "));
        ui.views = VIEWS_MAX;
        assert!(!keys_of(&ui.board_keys(&items, false)).contains(&"d"));
        // In a terminal the same letters, with Ctrl+Shift.
        ui.mode = Mode::Focus;
        let focus = ui.focus_keys(&items, false);
        assert!(focus.iter().any(|h| h.key == "g" && h.chord));
        // A view without the keys says only how to bring them there.
        ui.keys_here = false;
        let line = ui.bottom(&items);
        assert_eq!(keys_of(&line.hints), ["g"]);
        assert!(line.hints[0].chord);
        // A browser view is one view: no such keys.
        let mut web = Ui::new(Mode::Overview, 1.0);
        web.toggle_key = "ctrl+shift+h";
        assert!(!keys_of(&web.board_keys(&items, false)).contains(&"d"));
    }

    #[test]
    fn a_short_line_drops_whole_keys_the_least_needed_first_and_keeps_their_order() {
        let hints = vec![
            hint("enter", "open", 0),
            hint("t", "thread", 4),
            hint("/", "find", 1),
            hint("p", "parent", 4),
            hint("?", "all keys", 0),
        ];
        let all = line_width("", &hints);
        assert_eq!(
            all,
            "enter open   t thread   / find   p parent   ? all keys".len()
        );
        assert_eq!(fit_hints("", &hints, all), hints, "room for all: all");
        // One short: the last of the least needed goes first.
        assert_eq!(
            keys_of(&fit_hints("", &hints, all - 1)),
            ["enter", "t", "/", "?"]
        );
        assert_eq!(keys_of(&fit_hints("", &hints, 32)), ["enter", "/", "?"]);
        assert_eq!(keys_of(&fit_hints("", &hints, 31)), ["enter", "?"]);
        for room in 0..all {
            let kept = fit_hints("", &hints, room);
            assert!(line_width("", &kept) <= room, "never wider than the room");
        }
        // A lead takes its room first, and three spaces before the keys.
        let lead = "nothing is waiting for you";
        assert_eq!(
            keys_of(&fit_hints(lead, &hints, lead.len() + 3 + 10)),
            ["enter"]
        );
    }

    #[test]
    fn the_load_chart_takes_only_the_least_needed_keys_place_and_its_label_none() {
        let hints = vec![
            hint("enter", "open", 0),
            hint("t", "thread", CHART_OUTRANKS),
            hint("/", "find", 1),
        ];
        let all = line_width("", &hints);
        let (label, bars) = (12, 8);
        // Room for everything: keys, bars and label.
        let (kept, l, b) = line_and_chart("", &hints, all + 3 + bars + 1 + label, label, bars);
        assert_eq!((kept.len(), l, b), (3, true, true));
        // A little less: the label goes, never a key.
        let (kept, l, b) = line_and_chart("", &hints, all + 3 + bars, label, bars);
        assert_eq!((kept.len(), l, b), (3, false, true));
        // Less: the bars take the place of the least needed key.
        let (kept, l, b) = line_and_chart("", &hints, all, label, bars);
        assert_eq!((keys_of(&kept), l, b), (vec!["enter", "/"], false, true));
        // Never the place of a key that is needed more.
        let needed = vec![hint("enter", "open", 0), hint("/", "find", 1)];
        let tight = line_width("", &needed);
        let (kept, l, b) = line_and_chart("", &needed, tight, label, bars);
        assert_eq!((kept, l, b), (needed, false, false));
    }

    #[test]
    fn m_turns_the_load_chart_off_and_on() {
        let items = board(&[("shop", 0, 1)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        assert!(ui.meter_on, "on unless the user turned it off");
        assert_eq!(
            ui.apply(Cmd::Meter, &items, 1200.0, 800.0, 0),
            Effect::Meter(false)
        );
        assert_eq!(
            ui.apply(Cmd::Meter, &items, 1200.0, 800.0, 0),
            Effect::Meter(true)
        );
        assert!(keys_of(&ui.board_keys(&items, true)).contains(&"m"));
        assert!(!keys_of(&ui.board_keys(&items, false)).contains(&"m"));
    }

    #[test]
    fn chords_name_ctrl_shift_once() {
        let hints = vec![
            hint("shift+pgup", "back", 3),
            chord("h", "board", 0),
            chord("j", "next", 0),
        ];
        assert_eq!(
            line_width("", &hints),
            "shift+pgup back   ctrl+shift +  h board   j next".len()
        );
        assert_eq!(line_width("", &hints[..1]), "shift+pgup back".len());
    }

    #[test]
    fn the_board_line_names_what_works_on_the_selected_tile() {
        let mut items = board(&[("shop", 0, 1), ("billing", 0, 2), ("docs", 0, 0)]);
        items[2].state = State::NeedsYou;
        let mut ui = Ui::new(Mode::Overview, 1.0);
        let line = ui.bottom(&items);
        assert!(!line.loud && line.lead.is_empty());
        let keys = keys_of(&line.hints);
        assert_eq!(keys[..2], ["enter", "j"]);
        assert_eq!(line.hints[1].does, "next waiting \u{b7} 1", "how many wait");
        assert_eq!(keys.last(), Some(&"?"), "the list of all keys, always");
        assert!(
            keys.contains(&"1-9"),
            "three worktrees: numbers go somewhere"
        );
        assert!(!keys.contains(&"o"), "no browser view to open");
        assert!(!keys.contains(&"t"), "no thread linked: t would go nowhere");
        items[0].thread = true;
        assert!(
            keys_of(&ui.bottom(&items).hints).contains(&"t"),
            "a thread to open"
        );
        ui.cursor = 1;
        assert!(
            !keys_of(&ui.bottom(&items).hints).contains(&"t"),
            "only the selected one counts"
        );

        // A worktree nobody is in: what can be started there.
        ui.cursor = 3;
        let line = ui.bottom(&items);
        assert_eq!(line.hints[0], hint("enter", "shell here", 0));
        assert!(!keys_of(&line.hints).contains(&"t"));

        // A question takes the lead, loud, with its answers.
        ui.cursor = 0;
        ui.confirm_close = true;
        let line = ui.bottom(&items);
        assert!(line.loud && line.lead.starts_with("close \"shell\""));
        assert_eq!(keys_of(&line.hints), ["y", "any other key"]);

        // News stands first; the keys follow as far as they fit.
        ui.confirm_close = false;
        ui.message = Some("nothing is waiting for you".into());
        let line = ui.bottom(&items);
        assert!(line.loud && line.lead == "nothing is waiting for you");
        assert_eq!(keys_of(&line.hints)[0], "enter");
    }

    #[test]
    fn in_focus_the_line_names_the_chords_that_go_somewhere_from_here() {
        let mut items = board(&[("shop", 0, 1), ("billing", 0, 2)]);
        items[0].thread = true;
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.browser_key = true;
        let line = ui.bottom(&items);
        let keys = keys_of(&line.hints);
        assert!(line
            .hints
            .iter()
            .filter(|h| h.key != "shift+pgup")
            .all(|h| h.chord));
        for key in [
            "h", "j", "f", "b", "l", "a", "n", "w", "t", "c", "v", "o", "1-9",
        ] {
            assert!(keys.contains(&key), "{key} in {keys:?}");
        }
        items[0].thread = false;
        let no_thread = ui.bottom(&items);
        let without = keys_of(&no_thread.hints);
        assert!(!without.contains(&"t"), "no thread linked: {without:?}");
        items[0].thread = true;
        // Alone in its worktree: nothing to put beside it, but the lights go on.
        assert!(!keys.contains(&"s") && keys.contains(&"left/right"));
        ui.cursor = 1;
        let keys = keys_of(&ui.focus_keys(&items, false)).join(" ");
        assert!(keys.contains("left/right") && keys.contains(" s "));
        ui.beside = true;
        let line = ui.bottom(&items);
        assert!(line.hints.iter().any(|h| h.does == "one at a time"));

        // The browser keeps Ctrl+Shift+N, T, W and R, and has no browser view to open.
        ui.toggle_key = "ctrl+shift+h";
        let keys = keys_of(&ui.bottom(&items).hints).join(" ");
        for key in [" n ", " w ", " t ", " r ", " o "] {
            assert!(!keys.contains(key), "{key} in {keys}");
        }
    }

    #[test]
    fn an_open_line_names_its_own_keys() {
        let items = board(&[("shop", 0, 1)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.apply(Cmd::NewWork, &items, 1200.0, 800.0, 0);
        let line = ui.bottom(&items);
        assert_eq!(
            keys_of(&line.hints),
            ["enter", "tab", "shift+tab", "esc", "ctrl+v"]
        );
        assert_eq!(line.hints[1].does, "model: default");
        assert_eq!(line.hints[2].does, "from: here");
        ui.apply(Cmd::Down, &items, 1200.0, 800.0, 0);
        assert_eq!(ui.bottom(&items).hints[1].does, "model: opus");
        ui.apply(Cmd::Base, &items, 1200.0, 800.0, 0);
        assert_eq!(ui.bottom(&items).hints[2].does, "from: main");
        ui.apply(Cmd::Cancel, &items, 1200.0, 800.0, 0);
        ui.apply(Cmd::Find, &items, 1200.0, 800.0, 0);
        assert_eq!(
            keys_of(&ui.bottom(&items).hints),
            ["up/down", "enter", "esc", "ctrl+v"]
        );
    }

    #[test]
    fn dictated_text_is_typed_where_a_key_would_go_without_its_line_breaks() {
        let items = board(&[("shop", 0, 1)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        // The board's letters are commands: dictation there goes nowhere.
        ui.ime_preedit("fix the");
        assert_eq!(ui.preedit, None);
        assert_eq!(ui.ime_commit("fix the tests"), Typed::Nowhere);
        ui.mode = Mode::Focus;
        ui.ime_preedit("fix the");
        assert_eq!(ui.preedit.as_deref(), Some("fix the"));
        assert_eq!(
            ui.ime_commit("fix the\ntests\r"),
            Typed::Terminal("fix the tests ".into())
        );
        assert_eq!(ui.preedit, None);
        assert_eq!(ui.ime_commit(""), Typed::Nowhere);
        // A question on screen takes the next key, not dictation.
        ui.confirm_close = true;
        assert_eq!(ui.ime_commit("yes"), Typed::Nowhere);
        ui.confirm_close = false;
        // An open line takes it, on one line, and shows no words at the cursor.
        ui.apply(Cmd::Agent, &items, 1200.0, 800.0, 0);
        ui.ime_preedit("half");
        assert_eq!(ui.preedit, None);
        assert_eq!(ui.ime_commit("add a test"), Typed::Line);
        assert_eq!(ui.input.as_ref().unwrap().text, "add a test");
    }

    #[test]
    fn while_the_browser_view_dictates_the_bottom_line_says_so_and_how_it_ends() {
        let items = board(&[("shop", 0, 1)]);
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.toggle_key = "ctrl+shift+h";
        // The browser view names its key for it; the window has none.
        assert!(keys_of(&ui.focus_keys(&items, false)).contains(&"ctrl+;"));
        let window = Ui::new(Mode::Focus, 1.0);
        assert!(!keys_of(&window.focus_keys(&items, false)).contains(&"ctrl+;"));
        ui.dictating = true;
        let line = ui.bottom(&items);
        assert_eq!(line.lead, DICTATING);
        assert!(line.loud);
        assert_eq!(keys_of(&line.hints)[0], "esc");
        // In an open line its keys stay; the lead says dictation is on.
        ui.apply(Cmd::Agent, &items, 1200.0, 800.0, 0);
        let line = ui.bottom(&items);
        assert_eq!(line.lead, DICTATING);
        assert!(keys_of(&line.hints).contains(&"enter"));
    }

    #[test]
    fn all_keys_open_on_question_mark_and_any_key_closes_them_doing_nothing_else() {
        let items = board(&[("shop", 0, 1), ("billing", 0, 1)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.apply(Cmd::Keys, &items, 1200.0, 800.0, 0);
        assert!(ui.keys);
        assert_eq!(keys_of(&ui.bottom(&items).hints), ["any key"]);
        ui.apply(Cmd::Right, &items, 1200.0, 800.0, 0);
        assert!(!ui.keys);
        assert_eq!(ui.cursor, 0, "the key only closed the list");
        // The list holds every key, of the board and of a terminal.
        let board_keys = keys_of(&ui.board_keys(&items, true)).join(" ");
        let focus_keys = keys_of(&ui.focus_keys(&items, true)).join(" ");
        assert!(board_keys.contains("enter") && board_keys.contains(" o"));
        for key in [
            "h", "j", "s", "f", "b", "l", "a", "n", "w", "t", "c", "v", "o",
        ] {
            assert!(
                focus_keys.split(' ').any(|k| k == key),
                "{key} in {focus_keys}"
            );
        }
    }

    #[test]
    fn in_focus_the_bottom_line_gets_its_row_and_the_columns_the_rest() {
        let items = board(&[("billing", 0, 2)]);
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.beside = true;
        // A click in the bottom line is in no column.
        let foot = ui.foot_h();
        assert!(foot > 0.0);
        ui.apply(
            Cmd::Click(900.0, 800.0 - foot / 2.0),
            &items,
            1200.0,
            800.0,
            0,
        );
        assert_eq!(ui.cursor, 0);
        ui.apply(Cmd::Click(900.0, 400.0), &items, 1200.0, 800.0, 0);
        assert_eq!(ui.cursor, 1, "above it, the right column");
    }

    #[test]
    fn a_letter_does_the_same_on_the_board_and_with_ctrl_shift_in_a_terminal() {
        use crate::keys::{letter_cmd, overview_cmd};
        use winit::keyboard::Key;
        let items = board(&[("shop", 0, 2), ("docs", 0, 1)]);
        let ui = Ui::new(Mode::Overview, 1.0);
        let letters = |hints: Vec<Hint>, chords: bool| -> Vec<String> {
            hints
                .into_iter()
                .filter(|h| h.chord == chords)
                .flat_map(|h| h.key.split(", ").map(String::from).collect::<Vec<_>>())
                .filter(|k| k.chars().count() == 1 && k.chars().all(char::is_alphabetic))
                .collect()
        };
        let on_board = letters(ui.board_keys(&items, true), false);
        let in_terminal = letters(ui.focus_keys(&items, true), true);
        for k in &on_board {
            let cmd = overview_cmd(&Key::Character(k.as_str().into()), false);
            match letter_cmd(k) {
                Some(same) => {
                    assert_eq!(cmd, same, "{k}");
                    assert!(
                        in_terminal.contains(k),
                        "{k} on the board, so in a terminal"
                    );
                }
                None => assert!(
                    ["p", "m", "k"].contains(&k.as_str()),
                    "{k} only on the board"
                ),
            }
        }
        for k in &in_terminal {
            if ["c", "v", "o"].contains(&k.as_str()) {
                assert_eq!(letter_cmd(k), None, "{k} is the terminal's own");
                continue;
            }
            assert!(letter_cmd(k).is_some(), "{k} means something");
            assert!(on_board.contains(k), "{k} in a terminal, so on the board");
        }
        // hjkl no longer move: arrows do. `k` gives a number (#185).
        assert_eq!(
            overview_cmd(&Key::Character("k".into()), false),
            Cmd::Number
        );
        assert_eq!(
            overview_cmd(&Key::Character("0".into()), false),
            Cmd::Jump(0)
        );
        assert_eq!(
            overview_cmd(&Key::Character("L".into()), false),
            Cmd::Launch
        );
        assert_eq!(overview_cmd(&Key::Character("/".into()), false), Cmd::Find);
    }

    /// Items of `board` with these numbers given, by index.
    fn numbered_board(spec: &[(&str, u8, usize)], numbers: &[(usize, u8)]) -> Vec<Item> {
        let mut items = board(spec);
        for (i, n) in numbers {
            items[*i].number = Some(*n);
        }
        items
    }

    #[test]
    fn names_in_the_row_are_cut_longest_first_and_not_below_a_few_letters() {
        // Room for all: whole.
        assert_eq!(fit_names(&[5, 12, 3], 30, 4), Some(vec![5, 12, 3]));
        // The longest gives first, short names stay whole.
        assert_eq!(fit_names(&[5, 12, 3], 16, 4), Some(vec![5, 8, 3]));
        assert_eq!(fit_names(&[20, 20, 2], 20, 4), Some(vec![9, 9, 2]));
        // Not even four letters each: no names at all.
        assert_eq!(fit_names(&[20, 20, 20], 11, 4), None);
        assert_eq!(fit_names(&[], 0, 4), Some(vec![]));
    }

    /// Ten terminals with long titles, numbered 0 to 9 from the last one back.
    fn ten_long() -> Vec<Item> {
        let mut items = board(&[("shop", 0, 6), ("api", 0, 5)]);
        for (k, item) in items.iter_mut().enumerate() {
            item.title = format!("agent{k}: a long task that takes up a whole lot of the row");
        }
        items[0].title = "top".into();
        for n in 0..10u8 {
            items[10 - n as usize].number = Some(n);
        }
        items
    }

    #[test]
    fn the_row_holds_ten_numbers_in_their_order_in_a_small_window() {
        let ui = Ui::new(Mode::Overview, 1.0);
        let items = board(&[("shop", 0, 2)]);
        assert_eq!(ui.row_h(&items), 0.0, "no number, no row");
        let items = ten_long();
        assert!(ui.row_h(&items) > 0.0);
        let (w, cw) = (1100.0, 7.0);
        let row = ui.row_layout(&items, w, cw);
        let numbers: Vec<u8> = row.iter().map(|e| e.number).collect();
        assert_eq!(numbers, (0..10).collect::<Vec<u8>>());
        assert_eq!(row[0].index, 10);
        // All inside the window, in order, none over the next.
        assert!(
            row.last().unwrap().to <= w - 18.0,
            "{}",
            row.last().unwrap().to
        );
        assert!(row.windows(2).all(|p| p[0].to < p[1].from));
        // Cut to the same length, with a few letters left to tell them apart.
        let lens: Vec<usize> = row.iter().map(|e| e.name.chars().count()).collect();
        assert!(
            lens.iter().all(|l| *l >= ROW_NAME_LEAST && *l == lens[0]),
            "{lens:?}"
        );
        assert!(row[0].name.starts_with("agent1") && row[0].name.ends_with('\u{2026}'));
        // Narrower still: the numbers and lights alone, and still all inside.
        let row = ui.row_layout(&items, 500.0, cw);
        assert!(row.iter().all(|e| e.name.is_empty()));
        assert!(row.last().unwrap().to <= 500.0);
        // Wide enough: whole names; the short one is never padded or cut.
        let row = ui.row_layout(&items, 9000.0, cw);
        assert!(row.iter().all(|e| e.name == items[e.index].title));
    }

    #[test]
    fn the_row_pushes_the_board_down_only_while_numbers_are_given() {
        let ui = Ui::new(Mode::Overview, 1.0);
        let plain = board(&[("shop", 0, 2), ("api", 0, 1)]);
        let numbered = numbered_board(&[("shop", 0, 2), ("api", 0, 1)], &[(2, 0)]);
        let top = |items: &[Item]| ui.plan(items, 1200.0, 800.0).rects[0].y;
        assert!(top(&numbered) >= top(&plain) + ui.row_h(&numbered));
    }

    #[test]
    fn a_click_on_the_row_opens_that_terminal_where_the_last_frame_drew_it() {
        let items = ten_long();
        let mut ui = Ui::new(Mode::Overview, 1.0);
        let (w, cw) = (1100.0, 7.0);
        // Before any frame drew the row there is nothing to hit.
        ui.apply(Cmd::Click(30.0, 50.0), &items, w, 800.0, 0);
        assert_eq!((ui.cursor, ui.mode), (0, Mode::Overview));
        ui.row_at = Some((44.0, cw));
        let row = ui.row_layout(&items, w, cw);
        let mid = |e: &RowEntry| (e.from + e.to) / 2.0;
        // Below the row: the board's own click, not the row's.
        ui.apply(
            Cmd::Click(mid(&row[3]), 44.0 + ui.row_h(&items) + 200.0),
            &items,
            w,
            800.0,
            0,
        );
        assert_ne!(ui.cursor, row[3].index);
        ui.set_mode(Mode::Overview, 0);
        ui.cursor = 0;
        ui.apply(Cmd::Click(mid(&row[3]), 50.0), &items, w, 800.0, 0);
        assert_eq!((ui.cursor, ui.mode), (row[3].index, Mode::Focus));
        // In focus the row stands at the top; the gap between two counts to the nearer.
        ui.row_at = Some((0.0, cw));
        ui.apply(Cmd::Click(row[6].to + cw, 5.0), &items, w, 800.0, 0);
        assert_eq!(ui.cursor, row[6].index);
        ui.apply(Cmd::Click(row[7].from - cw, 5.0), &items, w, 800.0, 0);
        assert_eq!(ui.cursor, row[7].index);
        // Taken back meanwhile: the number's terminal now is the one that opens.
        let mut moved = items.clone();
        moved[row[7].index].number = None;
        moved[1].number = Some(7);
        ui.apply(
            Cmd::Click(mid(&ui.row_layout(&moved, w, cw)[7]), 5.0),
            &moved,
            w,
            800.0,
            0,
        );
        assert_eq!(ui.cursor, 1);
    }

    #[test]
    fn k_then_a_digit_gives_the_selected_terminal_that_number() {
        let items = numbered_board(&[("shop", 0, 2), ("docs", 0, 1)], &[(2, 4)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.cursor = 1;
        ui.apply(Cmd::Number, &items, 1200.0, 800.0, 0);
        assert!(ui.numbering && ui.asking());
        assert!(
            ui.bottom(&items).lead.starts_with("number for"),
            "{:?}",
            ui.bottom(&items)
        );
        // The number another terminal has moves here, and the line says from which.
        let done = ui.apply(Cmd::Jump(4), &items, 1200.0, 800.0, 0);
        assert_eq!(done, Effect::Number(1, 4));
        assert!(!ui.asking());
        let said = ui.message.clone().unwrap();
        assert!(
            said.starts_with("4 is") && said.contains("no longer"),
            "{said}"
        );
        // The same number again takes it back.
        let items = numbered_board(&[("shop", 0, 2), ("docs", 0, 1)], &[(1, 4)]);
        ui.apply(Cmd::Number, &items, 1200.0, 800.0, 0);
        assert_eq!(
            ui.apply(Cmd::Jump(4), &items, 1200.0, 800.0, 0),
            Effect::Number(1, 4)
        );
        assert!(ui.message.clone().unwrap().ends_with("has no number now"));
        // Zero is a number too.
        ui.apply(Cmd::Number, &items, 1200.0, 800.0, 0);
        assert_eq!(
            ui.apply(Cmd::Jump(0), &items, 1200.0, 800.0, 0),
            Effect::Number(1, 0)
        );
    }

    #[test]
    fn while_remora_waits_for_the_number_no_other_key_acts() {
        let items = board(&[("shop", 0, 2), ("docs", 0, 1)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        for cmd in [
            Cmd::Cancel,
            Cmd::Other,
            Cmd::Close,
            Cmd::Next,
            Cmd::Agent,
            Cmd::Right,
        ] {
            ui.apply(Cmd::Number, &items, 1200.0, 800.0, 0);
            assert_eq!(
                ui.apply(cmd, &items, 1200.0, 800.0, 0),
                Effect::None,
                "{cmd:?}"
            );
            assert!(
                !ui.asking() && ui.input.is_none() && !ui.confirm_close,
                "{cmd:?}"
            );
            assert_eq!((ui.cursor, ui.mode), (0, Mode::Overview), "{cmd:?}");
        }
        // A number past 9 (from a script) gives none either.
        ui.apply(Cmd::Number, &items, 1200.0, 800.0, 0);
        assert_eq!(
            ui.apply(Cmd::Jump(12), &items, 1200.0, 800.0, 0),
            Effect::None
        );
    }

    #[test]
    fn k_on_a_tile_without_a_terminal_or_in_a_terminal_gives_nothing() {
        let items = board(&[("shop", 0, 1), ("docs", 0, 0)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.cursor = 1;
        ui.apply(Cmd::Number, &items, 1200.0, 800.0, 0);
        assert!(!ui.numbering);
        assert_eq!(ui.message.as_deref(), Some(crate::board::NO_NUMBER_HERE));
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.apply(Cmd::Number, &items, 1200.0, 800.0, 0);
        assert!(!ui.numbering, "in a terminal k is the program's");
    }

    #[test]
    fn once_numbers_are_given_a_digit_opens_exactly_that_terminal() {
        let spec = [("shop", 0, 2), ("docs", 0, 1), ("api", 0, 2)];
        // None given: digits count worktrees, as before.
        let items = board(&spec);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.apply(Cmd::Jump(3), &items, 1200.0, 800.0, 0);
        assert_eq!((ui.cursor, ui.mode), (3, Mode::Focus));
        // Given: 3 is the terminal with 3, whatever its place; 1 is nobody's.
        let items = numbered_board(&spec, &[(4, 3), (1, 0)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.apply(Cmd::Jump(1), &items, 1200.0, 800.0, 0);
        assert_eq!(
            (ui.cursor, ui.mode),
            (0, Mode::Overview),
            "a digit nobody has"
        );
        assert_eq!(
            ui.message.as_deref(),
            Some("no terminal has 1: k gives one")
        );
        ui.apply(Cmd::Jump(3), &items, 1200.0, 800.0, 0);
        assert_eq!((ui.cursor, ui.mode), (4, Mode::Focus));
        // The same again stays there: walking the worktree is for counted numbers.
        ui.apply(Cmd::Jump(3), &items, 1200.0, 800.0, 0);
        assert_eq!(ui.cursor, 4);
        ui.apply(Cmd::Jump(0), &items, 1200.0, 800.0, 0);
        assert_eq!((ui.cursor, ui.mode), (1, Mode::Focus));
        // The keys say so.
        let keys: Vec<String> = ui
            .focus_keys(&items, false)
            .into_iter()
            .map(|h| h.key)
            .collect();
        assert!(keys.contains(&"0-9".to_string()) && !keys.contains(&"1-9".to_string()));
        ui.go(Mode::Overview, items.len(), 0);
        let keys: Vec<String> = ui
            .board_keys(&items, false)
            .into_iter()
            .map(|h| h.key)
            .collect();
        assert!(keys.contains(&"0-9".to_string()) && keys.contains(&"k".to_string()));
    }

    #[test]
    fn what_a_letter_starts_on_the_board_it_starts_from_a_terminal_too() {
        let items = board(&[("shop", 0, 2)]);
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.apply(Cmd::Agent, &items, 1200.0, 800.0, 0);
        let line = ui.input.clone().expect("the agent's line");
        assert!(
            line.agent && line.at.is_none(),
            "beside the terminal in focus"
        );
        ui.apply(Cmd::Cancel, &items, 1200.0, 800.0, 0);
        ui.apply(Cmd::Launch, &items, 1200.0, 800.0, 0);
        assert!(ui.input.take().is_some_and(|i| i.launch));
        assert_eq!(
            ui.apply(Cmd::New, &items, 1200.0, 800.0, 0),
            Effect::Start(false)
        );
        assert_eq!(
            ui.apply(Cmd::Thread, &items, 1200.0, 800.0, 0),
            Effect::Thread(0)
        );
        assert_eq!(ui.mode, Mode::Focus, "none of them leaves the terminal");
    }

    #[test]
    fn s_on_the_board_opens_the_worktree_side_by_side() {
        let items = board(&[("shop", 0, 1), ("billing", 0, 2), ("docs", 0, 0)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.cursor = 2;
        ui.apply(Cmd::Beside, &items, 1200.0, 800.0, 0);
        assert_eq!((ui.mode, ui.beside), (Mode::Focus, true));
        assert_eq!(ui.shown(&items), [1, 2]);
        // Again in focus: one at a time.
        ui.apply(Cmd::Beside, &items, 1200.0, 800.0, 0);
        assert!(!ui.beside);
        // A worktree nobody is in has nothing to open.
        ui.mode = Mode::Overview;
        ui.cursor = 3;
        ui.apply(Cmd::Beside, &items, 1200.0, 800.0, 0);
        assert_eq!(ui.mode, Mode::Overview);
    }

    #[test]
    fn the_question_to_close_takes_the_next_key_whatever_it_is() {
        let items = board(&[("shop", 0, 1)]);
        let mut ui = Ui::new(Mode::Overview, 1.0);
        ui.apply(Cmd::Close, &items, 1200.0, 800.0, 0);
        assert!(ui.confirm_close);
        // `n` would start a shell; here it only says no.
        assert_eq!(ui.apply(Cmd::New, &items, 1200.0, 800.0, 0), Effect::None);
        assert!(!ui.confirm_close);
        ui.apply(Cmd::Close, &items, 1200.0, 800.0, 0);
        assert_eq!(
            ui.apply(Cmd::Yes, &items, 1200.0, 800.0, 0),
            Effect::Close(0)
        );
    }

    #[test]
    fn x_in_a_terminal_closes_it_an_ended_one_at_once() {
        let mut items = board(&[("shop", 0, 2)]);
        items[1].state = State::Ended;
        let mut ui = Ui::new(Mode::Focus, 1.0);
        // A live terminal asks, and the question takes the next key away from it.
        ui.cursor = 0;
        assert_eq!(
            ui.bottom(&items)
                .hints
                .iter()
                .find(|h| h.key == "x")
                .map(|h| h.rank),
            Some(4)
        );
        assert_eq!(ui.apply(Cmd::Close, &items, 1200.0, 800.0, 0), Effect::None);
        assert!(ui.confirm_close && ui.asking());
        assert_eq!(
            ui.apply(Cmd::Yes, &items, 1200.0, 800.0, 0),
            Effect::Close(0)
        );
        assert!(!ui.asking());
        // An ended one has nothing left to lose, and says so first in the bottom line.
        ui.cursor = 1;
        let rank = |ui: &Ui| {
            ui.bottom(&items)
                .hints
                .iter()
                .find(|h| h.key == "x")
                .map(|h| h.rank)
        };
        assert_eq!(rank(&ui), Some(0), "the last thing left to do");
        assert_eq!(
            ui.apply(Cmd::Close, &items, 1200.0, 800.0, 0),
            Effect::Close(1)
        );
        assert!(!ui.confirm_close);
    }

    /// Hue in degrees and saturation (0-1) of a colour.
    fn hue_sat(c: [u8; 3]) -> (f32, f32) {
        let [r, g, b] = c.map(|v| v as f32 / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let d = max - min;
        let hue = if d == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        (hue, if max == 0.0 { 0.0 } else { d / max })
    }

    #[test]
    fn a_worktree_hue_never_reads_as_a_light_and_neighbours_differ() {
        let taken = [
            light(State::NeedsYou),
            light(State::Working),
            light(State::Unseen),
            tone(Tone::Good),
            tone(Tone::Bad),
            tone(Tone::Wait),
            tone(Tone::News),
        ];
        for hue in WORKTREE_HUES {
            let (h, sat) = hue_sat(hue);
            for t in taken {
                let (th, tsat) = hue_sat(t);
                let apart = (h - th).abs().min(360.0 - (h - th).abs());
                assert!(apart >= 30.0, "{hue:?} is {apart} degrees from {t:?}");
                assert!(sat < tsat, "{hue:?} is as loud as {t:?}");
            }
        }
        // By place on the board: the hue of a tile is its worktree's heading's.
        let items = board(&[("shop", 0, 1), ("billing", 0, 3), ("docs", 0, 1)]);
        let places: Vec<usize> = (0..items.len())
            .map(|i| worktree_place(&items, i))
            .collect();
        assert_eq!(places, [0, 1, 1, 1, 2]);
        for p in 0..5 {
            assert_ne!(worktree_hue(p), worktree_hue(p + 1));
        }
        // Neighbours differ in brightness too, not only in hue: at 4 px hue alone blurs.
        let luma = |c: [u8; 3]| 0.3 * c[0] as f32 + 0.59 * c[1] as f32 + 0.11 * c[2] as f32;
        for p in 0..WORKTREE_HUES.len() {
            let (a, b) = (worktree_hue(p), worktree_hue(p + 1));
            let (h1, _) = hue_sat(a);
            let (h2, _) = hue_sat(b);
            let hue_apart = (h1 - h2).abs().min(360.0 - (h1 - h2).abs());
            assert!(
                (luma(a) - luma(b)).abs() >= 40.0 || hue_apart >= 120.0,
                "{a:?} and {b:?} look alike"
            );
        }
    }

    #[test]
    fn a_worktree_being_made_says_its_step_and_time_with_moving_dots() {
        let at = |ms| making_words("fetching origin", ms);
        assert_eq!(at(0), "fetching origin \u{b7}   0 s");
        assert_eq!(at(1500), "fetching origin \u{b7}\u{b7}  1 s");
        assert_eq!(at(23_000), "fetching origin \u{b7}\u{b7}\u{b7} 23 s");
        // Same width as the dots move, so the time does not jump about.
        assert_eq!(at(0).chars().count() + 1, at(10_000).chars().count());
    }

    fn pin(id: &str, marks: &[crate::board::Mark], news: bool) -> Pin {
        let stages = ["test", "staging", "live"];
        Pin {
            id: format!("acme/{id}"),
            title: id.to_string(),
            cells: marks
                .iter()
                .zip(stages)
                .map(|(m, s)| crate::board::PinCell {
                    stage: s.into(),
                    mark: *m,
                    news: false,
                })
                .collect(),
            news,
        }
    }

    #[test]
    fn pinned_items_show_quietly_on_the_heading_and_never_down_to_nothing() {
        use crate::board::Mark::{Missing, Off, On, Some as Part, Unknown};
        let a = pin("widget.new-header", &[On, Part, Off], false);
        let b = pin("widget.fast-search", &[On, Off, Missing], false);
        let c = pin("widget.checkout-v2", &[Unknown, Unknown, Unknown], false);
        let words = |room| {
            let pins = [a.clone(), b.clone(), c.clone()];
            team_words(&[], &pins, room)
                .into_iter()
                .map(|(w, _)| w)
                .collect::<Vec<_>>()
        };
        // Room for all: the titles cut in the middle early, the marks whole.
        assert_eq!(
            words(200),
            [
                "widget.n…-header \u{25cf}\u{25d0}\u{25cb}",
                "widget.f…-search \u{25cf}\u{25cb}\u{2013}",
                "widget.c…kout-v2 ?"
            ]
        );
        // Less room: what does not fit is counted, and the count says one is not known.
        assert_eq!(
            words(30),
            ["widget.n…-header \u{25cf}\u{25d0}\u{25cb}", "+2 ?"]
        );
        // Hardly any: the count is the floor.
        assert_eq!(words(5), ["+3 ?"]);
        // No pins: news words alone, as before, and nothing when they do not fit.
        let news = ["widget.new-header: staging some".to_string()];
        assert_eq!(team_words(&news, &[], 4), Vec::<(String, bool)>::new());
        // News first, in its colour; the quiet ones after it.
        let mut n = a.clone();
        n.news = true;
        let shown = team_words(&news, &[b.clone(), n], 200);
        assert_eq!(shown[0], (news[0].clone(), true));
        assert!(!shown[1].1);
    }

    #[test]
    fn the_band_puts_news_first_and_keeps_it_while_the_user_stays_in_focus() {
        use crate::board::Mark::{Off, On};
        let mut pins: Vec<Pin> = (1..=5)
            .map(|k| pin(&format!("p{k}"), &[On, Off], false))
            .collect();
        pins[3].cells[1].news = true;
        let held = std::collections::HashSet::new();
        let (shown, more) = band_pins(&pins, &held);
        let ids: Vec<&str> = shown.iter().map(|p| p.title.as_str()).collect();
        assert_eq!(
            (ids, more),
            (vec!["p4", "p1", "p2"], 2),
            "the rest keep their order"
        );

        // Coming into focus holds the news; looking then makes it seen.
        let mut ui = Ui::new(Mode::Focus, 1.0);
        ui.team.pins.insert("k".into(), pins.clone());
        ui.hold_news(Some("k"));
        pins[3].cells[1].news = false;
        ui.team.pins.insert("k".into(), pins.clone());
        ui.hold_news(Some("k"));
        let (shown, _) = band_pins(ui.team.pins_of("k"), &ui.held.1);
        assert_eq!(shown[0].title, "p4", "still news in the band");
        assert_eq!(ui.band_rows("k"), 4, "three lines and +2 more");
        // Leaving focus lets it go.
        ui.hold_news(None);
        assert!(ui.held.1.is_empty());
        assert_eq!(ui.band_rows("none"), 0);
        assert_eq!(ui.band_h("none"), 0.0);
    }
}
