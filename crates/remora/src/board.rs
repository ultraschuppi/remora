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

/// What the controls need to know of one tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub state: State,
    pub title: String,
    pub group: Group,
}

/// The models `w` offers, after Claude Code's own default (no `--model`). Claude Code
/// takes these names as aliases for the newest of each.
pub const MODELS: [&str; 3] = ["opus", "sonnet", "haiku"];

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
    };
    tiles.iter().map(item).collect()
}

pub trait Tile {
    fn title(&self) -> String;
    fn state(&self) -> State;
    /// A few words on the state: why the agent waits, or the tool it is using.
    fn note(&self) -> Option<String>;
    /// Where it works: folder and branch.
    fn place(&self) -> Option<String>;
    /// The state of what the work there produced: its pull request and checks.
    fn badge(&self) -> Option<Badge>;
    /// The work it belongs to: its worktree, or failing that its folder.
    fn group(&self) -> Group;
    /// Columns and rows.
    fn grid(&self) -> (u16, u16);
    /// True when the grid never follows the window (a scripted session).
    fn fixed_size(&self) -> bool;
    fn screen(&self, f: &mut dyn FnMut(&vt100::Screen));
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
    Dim,
}

impl Tone {
    pub fn name(self) -> &'static str {
        match self {
            Tone::Good => "good",
            Tone::Bad => "bad",
            Tone::Wait => "wait",
            Tone::Dim => "dim",
        }
    }

    pub fn parse(name: &str) -> Tone {
        [Tone::Good, Tone::Bad, Tone::Wait]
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
    /// Any key that means nothing here. It still cancels a pending question.
    Other,
    /// Go to the next session that waits for the user; failing that, the next unseen one.
    Next,
    /// Start the user's shell in a new session.
    New,
    /// Start Claude Code in a new session, reporting to remora.
    Agent,
    /// Select session number N (from 1) and zoom into it.
    Jump(usize),
    /// Scroll the terminal in focus back by this many pages (negative: forward).
    Scroll(i32),
    /// Mark text in the terminal in focus: from row and column to row and column of what
    /// it shows, both ends included.
    Select(u16, u16, u16, u16),
    /// Copy the marked text; with nothing marked, all the terminal shows.
    Copy,
    /// To the terminal before or after this one in the same worktree.
    Sibling(i32),
    /// To the worktree before or after this one.
    Work(i32),
    /// Back to the terminal that was in focus before this one.
    Back,
    /// Open the line that finds a terminal by a few letters.
    Find,
    /// Open the line that makes a new worktree.
    NewWork,
    /// A character typed into the open line, the last one taken back, the line left.
    Char(char),
    Erase,
    Cancel,
    /// A click at a point of the window.
    Click(f32, f32),
}

impl Cmd {
    /// Pasted text as the keys that type it into a line: one line, control characters
    /// (newlines, tabs) become spaces.
    pub fn typing(text: &str) -> Vec<Cmd> {
        let clean = |c: char| if c.is_control() { ' ' } else { c };
        text.trim().chars().map(|c| Cmd::Char(clean(c))).collect()
    }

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
            "find" => Cmd::Find,
            "new-work" => Cmd::NewWork,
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
                } else if let Some(n) = word.strip_prefix("sibling:") {
                    Cmd::Sibling(n.parse().map_err(|_| format!("bad command {word}"))?)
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
    /// Make a new worktree from the line the user filled in (`Ui::submitted`), coming from
    /// the worktree of the tile at this index.
    NewWork(usize),
    /// Go back to the terminal that was in focus before.
    Back,
    /// Close the session at this index for good.
    Close(usize),
    /// Quit remora: the user said yes to cutting off the turns that run.
    Quit,
    /// Put the worktree at this index of `Ui::others` on the board, and select its tile.
    BringIn(usize),
    /// What the worktree of the tile at this index stands under, as the user chose
    /// (`Ui::chosen_parent`).
    Parent(usize),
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

/// What the window and the browser tab are called: it says how many terminals wait, so the
/// answer is in sight even when remora is not.
pub fn window_title(states: &[State]) -> String {
    match states.iter().filter(|s| **s == State::NeedsYou).count() {
        0 => "remora".to_string(),
        1 => "1 needs you \u{b7} remora".to_string(),
        n => format!("{n} need you \u{b7} remora"),
    }
}
