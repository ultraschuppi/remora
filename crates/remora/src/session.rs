//! One terminal session: the parsed screen plus where its output comes from. That is a
//! program on a pty this process owns, or a script (see `scenario.rs`). Viewers (the window,
//! browser tabs) subscribe and get the screen state, then the raw output.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

pub use crate::board::State;
use crate::board::Tile;
use crate::board::{Badge, Group};
use crate::git::{self, Pr, TeamReview};

/// Output newer than this counts as "working".
const WORKING_MS: u64 = 1200;
/// What a terminal was started as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The user's shell.
    Shell,
    /// Claude Code.
    Agent,
    /// Some other program; remora does not start it again by itself.
    Other,
}

/// One terminal as remembered between runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub dir: PathBuf,
    pub agent: bool,
    /// Claude Code's name for the conversation, when it told.
    pub resume: Option<String>,
    /// True while a turn runs that has not finished: if remora stops now, the turn is
    /// cut off, and the agent comes back marked as interrupted.
    pub turn_open: bool,
    /// The model the agent was started with (`--model`, given by remora or typed by hand),
    /// so it comes back with it. None: started without one, on Claude Code's own choice,
    /// and it comes back the same way. A model switched inside Claude Code (`/model`) is
    /// not seen.
    pub model: Option<String>,
    /// The key the user gave this terminal, 0 to 9 (#185).
    pub number: Option<u8>,
}

/// Why a restored agent waits for the user: its last turn was cut off when remora
/// stopped, and the restart did not pick it up again.
pub const INTERRUPTED: &str = "interrupted";

/// An agent that says it works but gave no sign for this long is called quiet: it may
/// have died without saying so.
const QUIET_MS: u64 = 5 * 60 * 1000;
/// A stretch of output at least this long, seen by nobody, leaves the session "unseen".
const BURST_MS: u64 = 1500;
/// A program that ends in front of the user leaves the board only if they typed into it
/// this long before: `exit`, `/exit`, Ctrl+D and Ctrl+C are all typed. Otherwise nobody
/// asked it to end, and it stays (#189).
pub const TYPED_BEFORE_END_MS: u64 = 10_000;
/// A conversation that ended at most this long before its terminal did is the one the
/// terminal comes back with (#180, #189).
const LEFT_BEFORE_END: Duration = Duration::from_secs(5);

/// Milliseconds since the app started, or a time a test sets by hand.
pub struct Clock {
    start: Instant,
    fixed: Option<AtomicU64>,
}

impl Clock {
    pub fn real() -> Arc<Clock> {
        Arc::new(Clock {
            start: Instant::now(),
            fixed: None,
        })
    }

    pub fn fixed() -> Arc<Clock> {
        Arc::new(Clock {
            start: Instant::now(),
            fixed: Some(AtomicU64::new(0)),
        })
    }

    pub fn set(&self, ms: u64) {
        if let Some(f) = &self.fixed {
            f.store(ms, Ordering::Relaxed);
        }
    }

    pub fn now(&self) -> u64 {
        match &self.fixed {
            Some(f) => f.load(Ordering::Relaxed),
            None => self.start.elapsed().as_millis() as u64,
        }
    }
}

impl Shared {
    fn watched(&self) -> bool {
        !self.watchers.is_empty()
    }
}

impl Shared {
    /// A menu of Claude Code is open for the draft: a command (`/he`) or a file (`@sr`).
    fn menu_open(&self) -> bool {
        let word = self.draft.rsplit(' ').next().unwrap_or("");
        !self.menu_shut
            && (word.starts_with('@') || self.draft.starts_with('/') && !self.draft.contains(' '))
    }
}

/// What agent hooks told about a session.
struct Agent {
    working: bool,
    /// Why the agent waits for the user, when it does.
    need: Option<String>,
    /// The tool of the last tool call.
    tool: Option<String>,
    /// Whether subagents, commands or schedules went on when the last turn ended.
    background: bool,
}

pub enum Msg {
    Output(Vec<u8>),
    Size(u16, u16),
    Exited,
}

#[derive(Default)]
struct Titles {
    title: Option<String>,
    links: crate::board::Links,
}

impl vt100::Callbacks for Titles {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        let text = String::from_utf8_lossy(title).trim().to_string();
        self.title = (!text.is_empty()).then_some(text);
    }

    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        self.links.unhandled_osc(screen, params);
    }
}

struct Shared {
    /// The key the user gave this terminal, 0 to 9 (#185). The hub gives it
    /// (`Hub::give_number`), so no two terminals have one number.
    number: Option<u8>,
    /// What its processes burn, in percent of one core, once that stayed above one core
    /// for `resources::BUSY_SECS` (#87).
    busy: Option<u32>,
    /// When output came that no frame has drawn yet: the first such chunk (#87).
    unpainted: Option<std::time::Instant>,
    /// Why a tile without a terminal stays on the board: what its worktree holds that is
    /// nowhere else (`git::unfinished`).
    kept: Option<String>,
    /// Worktrees a command here added, not yet handed to the hub.
    spun_out: Vec<PathBuf>,
    /// The conversation of a Claude Code found running below this terminal's process,
    /// started by hand where no hooks report (`Hub::find_agents`).
    found_agent: Option<String>,
    /// The `--model` of the Claude Code found running below the terminal.
    found_model: Option<String>,
    /// The process outside remora that runs this folder's conversation, found at a
    /// restore (#103): the conversation was not started a second time.
    outside: Option<u32>,
    /// A worktree being made for this dormant tile: the step git is in, and since when
    /// (the hub's clock), so the board shows it is alive (#112).
    making: Option<(String, u64)>,
    /// A command here pushed or worked on a pull request since its last lookup.
    pr_touched: bool,
    /// What the user typed since the last Enter or Ctrl+C, to know when a slash or @ menu
    /// is open: Esc then only closes it.
    draft: String,
    /// The menu of the draft was closed by Esc.
    menu_shut: bool,
    parser: vt100::Parser<Titles>,
    subs: Vec<Sender<Msg>>,
    exited: bool,
    /// When the program ended; and whether the user closed the terminal (#180).
    ended_at: Option<Instant>,
    closed: bool,
    /// The conversation that last ended here, with its model and when: an agent that
    /// signs off just before a quit from outside still comes back with it (#180).
    left: Option<(String, Option<String>, Instant)>,
    last_output: Option<u64>,
    burst_start: u64,
    unseen: bool,
    /// Who is looking at it right now: the window, browser views.
    watchers: Vec<u32>,
    /// Set once the session may leave the board: the user closed it, or it ended while
    /// they were looking at it, just after they typed into it (#189).
    dismissed: bool,
    /// When the user last typed into it (the session's clock): keys and pastes, not mouse
    /// or focus reports (#189).
    typed_at: Option<u64>,
    /// Present once an agent hook reported in.
    agent: Option<Agent>,
    /// The folder the agent works in, from its hooks.
    cwd: Option<String>,
    /// The git branch checked out there, read when a hook reports in.
    branch: Option<String>,
    /// A branch a scenario states for a scripted session.
    stated_branch: Option<String>,
    /// The work this belongs to, as the hub last sorted it.
    group: Group,
    /// The pull request of that branch, as last looked up.
    pr: Option<Pr>,
    /// What a team program says of its review (#146).
    review: Option<TeamReview>,
    /// When the agent last reported anything.
    last_hook: Option<u64>,
    /// Claude Code's own name for the conversation running here, from its hooks.
    agent_id: Option<String>,
    /// What that conversation cost so far, in micro-dollars, as last read.
    cost: Option<Option<u64>>,
    /// What was started here, as far as remora can start it again.
    kind: Kind,
}

struct Pty {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Gone once the terminal is hung up (`hang_up`).
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// The process started in the terminal, when the system said.
    pid: Option<u32>,
    /// Set once the system said that process ended. Not the same as the terminal
    /// ending: a closed pseudo console ends its output while its program may run on.
    ended: Arc<std::sync::atomic::AtomicBool>,
}

pub struct Session {
    pub id: u32,
    /// Shown until the program sets a title of its own.
    pub name: String,
    shared: Arc<Mutex<Shared>>,
    clock: Arc<Clock>,
    pty: Option<Pty>,
    /// The folder it was started in, when one was named.
    pub start_dir: Option<PathBuf>,
    /// True for a worktree with no terminal: a tile that only offers to start one.
    /// The program and its arguments; empty for what has none.
    pub command: Vec<String>,
    pub dormant: bool,
    /// A branch to show instead of reading it from disk (a scripted worktree).
    shown_branch: Option<String>,
}

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap()
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(2),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// The user's shell, when no command is given.
pub fn default_command() -> Vec<String> {
    if cfg!(windows) {
        let has_pwsh = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|d| d.join("pwsh.exe").is_file()))
            .unwrap_or(false);
        vec![if has_pwsh {
            "pwsh.exe"
        } else {
            "powershell.exe"
        }
        .into()]
    } else {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
        vec![shell, "-l".into()]
    }
}

fn new_shared(cols: u16, rows: u16, scrollback: usize) -> Arc<Mutex<Shared>> {
    Arc::new(Mutex::new(Shared {
        number: None,
        busy: None,
        unpainted: None,
        kept: None,
        parser: vt100::Parser::new_with_callbacks(
            nz(rows),
            nz(cols),
            scrollback,
            Titles::default(),
        ),
        subs: Vec::new(),
        exited: false,
        ended_at: None,
        closed: false,
        left: None,
        last_output: None,
        burst_start: 0,
        unseen: false,
        watchers: Vec::new(),
        dismissed: false,
        typed_at: None,
        agent: None,
        draft: String::new(),
        menu_shut: false,
        cwd: None,
        branch: None,
        stated_branch: None,
        group: Group::default(),
        pr: None,
        review: None,
        last_hook: None,
        agent_id: None,
        cost: None,
        spun_out: Vec::new(),
        found_agent: None,
        found_model: None,
        outside: None,
        making: None,
        pr_touched: false,
        kind: Kind::Other,
    }))
}

/// Takes output into the screen, passes it to the viewers and keeps the activity times.
fn feed(shared: &Mutex<Shared>, now: u64, bytes: &[u8]) -> Vec<u8> {
    let mut s = shared.lock().unwrap();
    s.parser.process(bytes);
    s.unpainted.get_or_insert_with(std::time::Instant::now);
    s.subs
        .retain(|tx| tx.send(Msg::Output(bytes.to_vec())).is_ok());
    if s.last_output
        .is_none_or(|t| now.saturating_sub(t) > WORKING_MS)
    {
        s.burst_start = now;
    }
    s.last_output = Some(now);
    // With an agent, its hooks say when a turn ends; output alone proves nothing.
    if s.agent.is_none() && !s.watched() && now - s.burst_start >= BURST_MS {
        s.unseen = true;
    }
    queries(bytes, s.parser.screen())
}

impl Session {
    /// Starts `command` on a new pty. `wake` runs (on another thread) after every change.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        id: u32,
        command: &[String],
        cols: u16,
        rows: u16,
        clock: Arc<Clock>,
        wake: Arc<dyn Fn() + Send + Sync>,
        env: &[(String, String)],
        cwd: Option<&std::path::Path>,
    ) -> Result<Arc<Session>, String> {
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(|e| format!("no pty: {e}"))?;
        let mut cmd = CommandBuilder::new(&command[0]);
        cmd.args(&command[1..]);
        let dir = match cwd {
            Some(dir) if dir.is_dir() => Some(dir.to_path_buf()),
            Some(dir) => return Err(format!("{} is not a folder", dir.display())),
            None => std::env::current_dir().ok(),
        };
        if let Some(dir) = dir {
            cmd.cwd(dir);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (key, value) in env {
            cmd.env(key, value);
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("cannot start {}: {e}", command[0]))?;
        drop(pair.slave);
        let killer = child.clone_killer();
        let pid = child.process_id();
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("no pty reader: {e}"))?;
        let writer = Arc::new(Mutex::new(
            pair.master
                .take_writer()
                .map_err(|e| format!("no pty writer: {e}"))?,
        ));
        let shared = new_shared(cols, rows, 5000);

        {
            let shared = shared.clone();
            let writer = writer.clone();
            let wake = wake.clone();
            let clock = clock.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 16384];
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    let reply = feed(&shared, clock.now(), &buf[..n]);
                    if !reply.is_empty() {
                        let mut w = writer.lock().unwrap();
                        let _ = w.write_all(&reply);
                        let _ = w.flush();
                    }
                    wake();
                }
                finish(&shared, clock.now());
                wake();
            });
        }
        let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            // On Windows the pty reader does not end when the program does, so watch the
            // program itself too.
            let shared = shared.clone();
            let ended = ended.clone();
            let clock = clock.clone();
            std::thread::spawn(move || {
                let _ = child.wait();
                // While its handle is still held: its number is not given to another yet.
                ended.store(true, std::sync::atomic::Ordering::SeqCst);
                // Let the reader drain what is left.
                std::thread::sleep(std::time::Duration::from_millis(150));
                finish(&shared, clock.now());
                wake();
            });
        }

        let name = std::path::Path::new(&command[0])
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| command[0].clone());
        Ok(Arc::new(Session {
            id,
            name,
            shared,
            clock,
            start_dir: cwd.map(Path::to_path_buf),
            command: command.to_vec(),
            dormant: false,
            shown_branch: None,
            pty: Some(Pty {
                writer,
                master: Mutex::new(Some(pair.master)),
                killer: Mutex::new(killer),
                pid,
                ended,
            }),
        }))
    }

    /// A session with no program behind it; its output comes from `feed`.
    pub fn scripted(id: u32, name: &str, cols: u16, rows: u16, clock: Arc<Clock>) -> Arc<Session> {
        Arc::new(Session {
            id,
            name: name.to_string(),
            shared: new_shared(cols, rows, 5000),
            clock,
            pty: None,
            start_dir: None,
            command: Vec::new(),
            dormant: false,
            shown_branch: None,
        })
    }

    /// Output for a scripted session.
    pub fn feed(&self, bytes: &[u8]) {
        feed(&self.shared, self.clock.now(), bytes);
    }

    /// True when the grid size is the script's and must stay as it is.
    pub fn fixed_size(&self) -> bool {
        self.pty.is_none()
    }

    /// The user's input to the terminal.
    pub fn write(&self, bytes: &[u8]) {
        if typed(bytes) {
            self.shared.lock().unwrap().typed_at = Some(self.clock.now());
        }
        self.cancel_prompt(bytes);
        if let Some(pty) = &self.pty {
            let mut w = pty.writer.lock().unwrap();
            let _ = w.write_all(bytes);
            let _ = w.flush();
        }
    }

    /// Esc or Ctrl+C ends the turn, and Claude Code runs no hook for that: the key is all
    /// there is to see. It does not when Esc only closes a slash or @ menu.
    fn cancel_prompt(&self, bytes: &[u8]) {
        let mut s = self.shared.lock().unwrap();
        let stop = bytes == b"\x03" || bytes == b"\x1b" && !s.menu_open();
        if bytes == b"\x1b" && s.menu_open() {
            s.menu_shut = true;
        } else if bytes.first() != Some(&0x1b) {
            s.menu_shut = false;
            for c in String::from_utf8_lossy(bytes).chars() {
                match c {
                    '\r' | '\n' | '\x03' => s.draft.clear(),
                    '\x7f' => {
                        s.draft.pop();
                    }
                    c if !c.is_control() => s.draft.push(c),
                    _ => {}
                }
            }
        }
        if !stop {
            return;
        }
        let Some(agent) = &mut s.agent else {
            return;
        };
        if agent.working {
            agent.working = false;
            agent.need = None;
            agent.tool = None;
        }
    }

    /// Pastes text, bracketed when the program asked for that.
    pub fn paste(&self, text: &str) {
        let bracketed = self.with_screen(|s| s.bracketed_paste());
        self.write(&crate::board::paste_bytes(text, bracketed));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let Some(pty) = &self.pty else {
            return;
        };
        let mut s = self.shared.lock().unwrap();
        let (r, c) = s.parser.screen().size();
        if (r.get(), c.get()) == (rows, cols) {
            return;
        }
        if let Some(master) = pty.master.lock().unwrap().as_ref() {
            let _ = master.resize(size(cols, rows));
        }
        s.parser.screen_mut().set_size(nz(rows), nz(cols));
        s.subs.retain(|tx| tx.send(Msg::Size(cols, rows)).is_ok());
    }

    /// Lets the session leave the board as soon as its program ends.
    pub fn close_when_ended(&self) {
        let mut s = self.shared.lock().unwrap();
        s.dismissed = true;
        s.closed = true;
    }

    /// Closes the session for good: ends the program and lets the session leave the board.
    pub fn kill(&self) {
        {
            let mut s = self.shared.lock().unwrap();
            s.dismissed = true;
            s.closed = true;
        }
        match &self.pty {
            Some(pty) => {
                let _ = pty.killer.lock().unwrap().kill();
            }
            None => finish(&self.shared, self.clock.now()),
        }
    }

    /// Asks the program to end as closing its terminal does, so that it can save first:
    /// on Windows its pseudo console is closed (the program gets CTRL_CLOSE_EVENT), on
    /// macOS and Linux it gets SIGHUP. May take a moment on Windows: call it on a thread.
    pub fn hang_up(&self) {
        let Some(pty) = &self.pty else {
            return;
        };
        #[cfg(windows)]
        {
            let master = pty.master.lock().unwrap().take();
            drop(master);
        }
        #[cfg(not(windows))]
        {
            let _ = pty.killer.lock().unwrap().kill();
        }
    }

    /// Whether the program started in the terminal has ended, as the system says: true
    /// for one without a terminal.
    pub fn program_ended(&self) -> bool {
        self.pty
            .as_ref()
            .is_none_or(|p| p.ended.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// Ends the program and all it started, at once, for one that did not end when hung
    /// up. Only while it runs: its process number is its own until remora has seen it end.
    /// `procs` is every process as (process, parent, started at).
    pub fn end_tree(&self, procs: &[(u32, u32, u64)]) {
        let Some(top) = self.pid().filter(|_| !self.program_ended()) else {
            return;
        };
        // The program itself through its own handle, the rest by number, the deepest first.
        if let Some(pty) = &self.pty {
            let _ = pty.killer.lock().unwrap().kill();
        }
        // Not in the snapshot: it has ended since, and so nothing below it is known.
        let Some(top_born) = procs.iter().find(|p| p.0 == top).map(|p| p.2) else {
            return;
        };
        // (process, started at), each with its start time from the snapshot.
        let mut tree = vec![(top, top_born)];
        let mut i = 0;
        while i < tree.len() {
            let (parent, born) = tree[i];
            // A child started after its parent: a number reused by another is not.
            let children: Vec<(u32, u64)> = procs
                .iter()
                .filter(|p| p.1 == parent && p.2 >= born && !tree.iter().any(|t| t.0 == p.0))
                .map(|p| (p.0, p.2))
                .collect();
            tree.extend(children);
            i += 1;
        }
        crate::hooks::kill_processes(tree.iter().skip(1).rev().copied());
        // On macOS and Linux the handle only hangs up: the program by number too.
        #[cfg(not(windows))]
        crate::hooks::kill_processes([(top, top_born)]);
    }

    /// The program of a scripted session ends by itself.
    pub fn end(&self) {
        finish(&self.shared, self.clock.now());
    }

    /// True when the session has ended and nothing is left to show.
    /// When output came that no frame has drawn yet, and from now on none: a frame has.
    pub fn take_unpainted(&self) -> Option<std::time::Instant> {
        self.shared.lock().unwrap().unpainted.take()
    }

    /// The user closed it; its process may still be on its way out.
    pub fn dismissed(&self) -> bool {
        self.shared.lock().unwrap().dismissed
    }

    pub fn gone(&self) -> bool {
        let s = self.shared.lock().unwrap();
        s.exited && s.dismissed
    }
    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        f(self.shared.lock().unwrap().parser.screen())
    }

    /// The web link at a row and column (`board::url_at`).
    pub fn link_at(&self, row: u16, col: u16) -> Option<String> {
        let s = self.shared.lock().unwrap();
        crate::board::url_at(s.parser.screen(), &s.parser.callbacks().links, row, col)
    }

    /// Columns and rows.
    pub fn grid(&self) -> (u16, u16) {
        let (rows, cols) = self.with_screen(|s| s.size());
        (cols.get(), rows.get())
    }

    /// The title the program set, else the name the session started with.
    pub fn title(&self) -> String {
        let s = self.shared.lock().unwrap();
        let title = s.parser.callbacks().title.clone();
        // A shell on Windows names itself by the full path of its program; the last
        // part says as much and leaves room for the rest.
        match title {
            Some(title) => program_name(&title).unwrap_or(title),
            None => self.name.clone(),
        }
    }

    /// Scrolls the view back by `delta` lines (negative: towards the present).
    pub fn scroll(&self, delta: i32) {
        let mut s = self.shared.lock().unwrap();
        let now = s.parser.screen().scrollback() as i32;
        s.parser
            .screen_mut()
            .set_scrollback((now + delta).max(0) as usize);
    }

    /// A wheel turn of `lines` over `cell`: goes to the program when it wants the wheel
    /// (see `keys::wheel`), else scrolls the view.
    pub fn wheel(&self, lines: i32, cell: (u16, u16)) {
        match self.with_screen(|s| crate::keys::wheel(s, lines, cell)) {
            Some(bytes) => self.write(&bytes),
            None => self.scroll(lines),
        }
    }

    pub fn exited(&self) -> bool {
        self.shared.lock().unwrap().exited
    }

    /// Tells the session whether the user has it in front of them. Looking clears "unseen".
    /// Says whether one viewer (the window, a browser view) is looking at the session.
    pub fn set_watched(&self, viewer: u32, watched: bool) {
        let mut s = self.shared.lock().unwrap();
        s.watchers.retain(|v| *v != viewer);
        if watched {
            s.watchers.push(viewer);
            s.unseen = false;
        }
    }

    pub fn state(&self) -> State {
        let now = self.clock.now();
        let s = self.shared.lock().unwrap();
        let fresh_output = s
            .last_output
            .is_some_and(|t| now.saturating_sub(t) < WORKING_MS);
        match &s.agent {
            _ if s.exited => State::Ended,
            _ if self.dormant => State::Dormant,
            Some(agent) if agent.need.is_some() => State::NeedsYou,
            Some(agent) if agent.working => State::Working,
            None if fresh_output => State::Working,
            _ if s.unseen => State::Unseen,
            _ => State::Idle,
        }
    }

    /// A few words on the state, when hooks gave some: why the agent waits, or the tool
    /// it is using.
    pub fn note(&self) -> Option<String> {
        let now = self.clock.now();
        let s = self.shared.lock().unwrap();
        let agent = s.agent.as_ref().filter(|_| !s.exited)?;
        // Neither a report nor output for a long time: say so, rather than "working".
        let last = s.last_hook.max(s.last_output).unwrap_or(now);
        let quiet = now.saturating_sub(last);
        let quiet = (quiet >= QUIET_MS).then(|| format!("quiet {}m", quiet / 60_000));
        match &agent.need {
            Some(need) => Some(need.clone()),
            None if agent.working => match (agent.tool.clone(), quiet) {
                (Some(tool), Some(quiet)) => Some(format!("{tool} \u{b7} {quiet}")),
                (tool, quiet) => tool.or(quiet),
            },
            None => None,
        }
    }

    /// The folder the agent reported, if any.
    pub fn cwd(&self) -> Option<String> {
        self.shared.lock().unwrap().cwd.clone()
    }

    /// The folder it works in: what its agent reported, else where it was started.
    pub fn dir(&self) -> Option<PathBuf> {
        let reported = self.shared.lock().unwrap().cwd.clone();
        reported
            .map(PathBuf::from)
            .or_else(|| self.start_dir.clone())
    }

    /// The git worktree it works in.
    pub fn worktree(&self) -> Option<PathBuf> {
        git::worktree_of(&self.dir()?)
    }

    /// Reads the branch again; a dormant tile also rewrites what it shows.
    pub fn refresh(&self) {
        let Some(dir) = self.dir() else {
            return;
        };
        let stated = self.shared.lock().unwrap().stated_branch.clone();
        let branch = self
            .shown_branch
            .clone()
            .or(stated)
            .or_else(|| git::branch_of(&dir));
        let mut s = self.shared.lock().unwrap();
        let changed = s.branch != branch;
        s.branch = branch;
        if self.dormant && (changed || s.last_output.is_none()) {
            let branch = s.branch.clone().unwrap_or("no branch".into());
            let text = format!(
                "\x1b[2J\x1b[H\x1b[2m{}\x1b[0m\r\n\r\n  branch \x1b[1m{branch}\x1b[0m\r\n\r\n  \x1b[2mno terminal here\x1b[0m\r\n\r\n  \x1b[1menter\x1b[0m shell    \x1b[1ma\x1b[0m agent    \x1b[1mx\x1b[0m hide",
                dir.display()
            );
            s.parser.process(text.as_bytes());
            s.last_output = Some(0);
        }
    }

    /// Keeps the conversation of an agent that could not be started this time, so it is
    /// not forgotten: the next start tries again.
    /// The conversation of this folder runs in that process outside remora; `None` once
    /// it ended.
    pub fn set_outside(&self, pid: Option<u32>) {
        self.shared.lock().unwrap().outside = pid;
    }

    pub fn outside(&self) -> Option<u32> {
        self.shared.lock().unwrap().outside
    }

    /// The step a worktree being made for this tile is in; the start stays the first
    /// step's. `None` once it is made or failed.
    pub fn set_making(&self, step: Option<&str>) {
        let now = self.clock.now();
        let mut s = self.shared.lock().unwrap();
        s.making = step.map(|step| {
            let since = s.making.as_ref().map_or(now, |(_, since)| *since);
            (step.to_string(), since)
        });
    }

    /// The step a worktree being made is in, and for how long it has been made (ms).
    pub fn making(&self) -> Option<(String, u64)> {
        let now = self.clock.now();
        let s = self.shared.lock().unwrap();
        s.making
            .as_ref()
            .map(|(step, since)| (step.clone(), now.saturating_sub(*since)))
    }

    pub fn remember_agent(&self, resume: Option<&str>) {
        let mut s = self.shared.lock().unwrap();
        s.kind = Kind::Agent;
        s.agent_id = resume.map(str::to_string);
    }

    /// States the branch of a scripted session.
    pub fn state_branch(&self, branch: &str) {
        let mut s = self.shared.lock().unwrap();
        s.stated_branch = Some(branch.to_string());
        s.branch = s.stated_branch.clone();
    }

    pub fn branch(&self) -> Option<String> {
        self.shared.lock().unwrap().branch.clone()
    }

    pub fn group(&self) -> Group {
        self.shared.lock().unwrap().group.clone()
    }

    pub fn set_group(&self, group: Group) {
        self.shared.lock().unwrap().group = group;
    }

    /// The folder of the work this belongs to: where a new terminal beside it starts.
    pub fn group_dir(&self) -> Option<PathBuf> {
        let key = self.group().key;
        Some(PathBuf::from(key)).filter(|dir| dir.is_dir())
    }

    pub fn set_kind(&self, kind: Kind) {
        self.shared.lock().unwrap().kind = kind;
    }

    /// What it takes to start this again after remora was closed: the folder, and for an
    /// agent the conversation to resume. None for what remora cannot bring back: a
    /// program named on the command line, a tile without a terminal, something ended.
    /// The worktrees commands here added since the last call.
    pub fn take_spun_out(&self) -> Vec<PathBuf> {
        std::mem::take(&mut self.shared.lock().unwrap().spun_out)
    }

    /// True once after a command here pushed or worked on a pull request.
    pub fn take_pr_touched(&self) -> bool {
        std::mem::take(&mut self.shared.lock().unwrap().pr_touched)
    }

    /// The process started in the terminal; None for one without a terminal.
    pub fn pid(&self) -> Option<u32> {
        self.pty.as_ref().and_then(|p| p.pid)
    }

    /// The conversation of Claude Code running here: from its hooks, else found below.
    pub fn conversation(&self) -> Option<String> {
        let s = self.shared.lock().unwrap();
        s.agent_id.clone().or_else(|| s.found_agent.clone())
    }

    /// What its conversation cost so far, in micro-dollars, when known.
    pub fn set_cost(&self, cost: Option<u64>) {
        self.shared.lock().unwrap().cost = Some(cost);
    }

    /// No cost to show: costs are turned off.
    pub fn clear_cost(&self) {
        self.shared.lock().unwrap().cost = None;
    }

    /// While an agent runs here and costs are on: what it cost so far, `Some(None)` when
    /// that could not be read.
    pub fn cost(&self) -> Option<Option<u64>> {
        let s = self.shared.lock().unwrap();
        s.agent.as_ref().filter(|_| !s.exited)?;
        s.cost
    }

    /// Says which conversation of Claude Code runs below this terminal, if any.
    /// What runs below the terminal: a Claude Code's conversation and the model it was
    /// started with, when one runs.
    pub fn set_found_agent(&self, id: Option<String>, model: Option<String>) {
        let mut s = self.shared.lock().unwrap();
        if id.is_none() {
            if let Some(gone) = s.found_agent.take() {
                s.left = Some((gone, s.found_model.clone(), Instant::now()));
            }
        }
        s.found_agent = id;
        s.found_model = model;
    }

    /// The key the user gave this terminal (#185).
    pub fn number(&self) -> Option<u8> {
        self.shared.lock().unwrap().number
    }

    /// Only the hub sets it, so that no two terminals have one number.
    pub(crate) fn set_number(&self, number: Option<u8>) {
        self.shared.lock().unwrap().number = number;
    }

    /// Whether remora starts this terminal again after a restart: a shell or an agent
    /// whose program runs. Its number comes back with it; another one's does not. A
    /// scripted terminal stands in for a shell or an agent, so it counts as one.
    pub fn comes_back(&self) -> bool {
        let s = self.shared.lock().unwrap();
        let kind = self.pty.is_none() || s.kind != Kind::Other;
        !self.dormant && kind && !s.exited
    }

    /// When the program ended, once it has.
    pub fn ended_at(&self) -> Option<Instant> {
        self.shared.lock().unwrap().ended_at
    }

    pub fn saved(&self) -> Option<Saved> {
        self.saved_counting(Duration::ZERO)
    }

    /// As `saved`, and a program that ended within `recent` counts as running, unless
    /// the user closed its terminal: when remora is asked to quit at a shutdown or a
    /// logout, the agents are often asked to end first (#180).
    pub fn saved_counting(&self, recent: Duration) -> Option<Saved> {
        self.saved_from(recent, true, true)
    }

    /// As `saved_counting`, without a conversation that ended here: it was moved to
    /// another terminal, which runs it now.
    pub fn saved_counting_without_left(&self, recent: Duration) -> Option<Saved> {
        self.saved_from(recent, false, true)
    }

    /// As `saved_counting`, with no conversation at all: it comes back in another
    /// terminal, which has the better claim to it (#189).
    pub fn saved_counting_without_conversation(&self, recent: Duration) -> Option<Saved> {
        self.saved_from(recent, false, false)
    }

    /// How strongly this terminal holds the conversation it would come back with: one
    /// whose program runs it beats one whose program ended with it, and of those, the
    /// one that ended later; one that only had it before beats neither (#189).
    pub fn claim_on(&self, conversation: &str) -> Option<(u8, Option<Instant>)> {
        let s = self.shared.lock().unwrap();
        let runs = s.agent_id.as_deref().or(s.found_agent.as_deref()) == Some(conversation);
        if runs {
            return Some(match s.exited {
                false => (2, None),
                true => (1, s.ended_at),
            });
        }
        let had = s.left.as_ref().filter(|(id, _, _)| id == conversation)?;
        Some((0, Some(had.2)))
    }

    /// The conversation that runs here, as the hooks said or as found below the shell.
    pub fn running_conversation(&self) -> Option<String> {
        let s = self.shared.lock().unwrap();
        s.agent_id.clone().or_else(|| s.found_agent.clone())
    }

    fn saved_from(&self, recent: Duration, with_left: bool, conversation: bool) -> Option<Saved> {
        if self.dormant || self.pty.is_none() {
            return None;
        }
        let dir = self.dir()?;
        let s = self.shared.lock().unwrap();
        // A shell in which an agent runs comes back as that agent.
        // What the hooks said, else what was found running below the terminal.
        // A conversation that ended within `recent` too, unless the user closed it.
        // A terminal that ended comes back with the conversation that ended just before
        // it did, however long ago that was (#189).
        let left = s.left.as_ref().filter(|(_, _, at)| {
            let lately = match s.ended_at {
                Some(end) => end.saturating_duration_since(*at) <= LEFT_BEFORE_END,
                None => at.elapsed() <= recent,
            };
            with_left && conversation && !s.closed && lately
        });
        let resume = (s.agent_id.clone().or_else(|| s.found_agent.clone()))
            .filter(|_| conversation)
            .or_else(|| left.map(|(id, _, _)| id.clone()));
        let agent = s.kind == Kind::Agent || resume.is_some();
        let turn_open = s
            .agent
            .as_ref()
            .is_some_and(|a| a.working || a.need.as_deref() == Some(INTERRUPTED));
        // Ended but still on the board: it comes back until the user closes it (#189).
        // Gone from the board: only for a quit from outside just after (#180).
        let running = !s.exited
            || (!s.closed && (!s.dismissed || s.ended_at.is_some_and(|at| at.elapsed() <= recent)));
        (running && s.kind != Kind::Other).then(|| Saved {
            dir,
            agent,
            resume,
            turn_open,
            // The terminal's own command, else the agent typed into it by hand.
            model: self
                .command
                .iter()
                .position(|a| a == "--model")
                .and_then(|i| self.command.get(i + 1).cloned())
                .or_else(|| s.found_model.clone())
                .or_else(|| left.and_then(|(_, model, _)| model.clone())),
            number: s.number,
        })
    }

    pub fn pr(&self) -> Option<Pr> {
        self.shared.lock().unwrap().pr.clone()
    }

    pub fn set_pr(&self, pr: Option<Pr>) {
        self.shared.lock().unwrap().pr = pr;
    }

    /// What a team program says of the review of its pull request. True when that changed.
    pub fn set_review(&self, review: Option<TeamReview>) -> bool {
        let mut s = self.shared.lock().unwrap();
        let changed = s.review != review;
        s.review = review;
        changed
    }

    /// What a team program says of the review of its pull request, if any does.
    pub fn review(&self) -> Option<TeamReview> {
        self.shared.lock().unwrap().review
    }

    pub fn badge(&self) -> Option<Badge> {
        let s = self.shared.lock().unwrap();
        let badge = s.pr.as_ref().map(|p| p.badge_with(s.review));
        with_kept(badge, s.kept.as_deref())
    }

    pub fn short_badge(&self) -> Option<Badge> {
        let s = self.shared.lock().unwrap();
        let badge = s.pr.as_ref().map(|p| p.short_badge_with(s.review));
        with_kept(badge, s.kept.as_deref())
    }

    /// Says why a tile without a terminal stays: `3 uncommitted`.
    pub fn set_kept(&self, why: Option<String>) {
        self.shared.lock().unwrap().kept = why;
    }

    /// Whether a program that is no agent has the alternate screen (`Tile::whole_screen`).
    pub fn whole_screen(&self) -> bool {
        let s = self.shared.lock().unwrap();
        let agent = s.kind == Kind::Agent
            || s.agent.is_some()
            || s.agent_id.is_some()
            || s.found_agent.is_some();
        !agent && s.parser.screen().alternate_screen()
    }

    /// What its processes burn, when it stayed above one core long enough to say.
    pub fn busy(&self) -> Option<u32> {
        let s = self.shared.lock().unwrap();
        s.busy.filter(|_| !s.exited)
    }

    /// True when that changed.
    pub fn set_busy(&self, busy: Option<u32>) -> bool {
        let mut s = self.shared.lock().unwrap();
        std::mem::replace(&mut s.busy, busy) != busy
    }

    /// A worktree with no terminal in it, as a tile.
    pub fn dormant(
        id: u32,
        dir: &Path,
        shown_branch: Option<&str>,
        clock: Arc<Clock>,
    ) -> Arc<Session> {
        let name = dir.file_name().map(|n| n.to_string_lossy().to_string());
        let session = Arc::new(Session {
            id,
            name: name.unwrap_or_else(|| dir.display().to_string()),
            shared: new_shared(64, 10, 0),
            clock,
            pty: None,
            start_dir: Some(dir.to_path_buf()),
            command: Vec::new(),
            dormant: true,
            shown_branch: shown_branch.map(str::to_string),
        });
        session.refresh();
        session
    }

    /// Where the agent works, in a few characters: the folder's name and its git branch.
    /// The same for a tile without a terminal; the board leaves out what its title says.
    pub fn place(&self) -> Option<String> {
        let dir = self.dir()?.to_string_lossy().to_string();
        let s = self.shared.lock().unwrap();
        let folder = dir
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()?;
        Some(match &s.branch {
            Some(branch) if branch != folder => format!("{folder} @ {branch}"),
            _ => folder.to_string(),
        })
    }

    /// True while an agent is in the middle of a turn: quitting now would cut it off.
    pub fn in_turn(&self) -> bool {
        let s = self.shared.lock().unwrap();
        !s.exited && s.agent.as_ref().is_some_and(|a| a.working)
    }

    /// True while a restart would cut off something of an agent's: its turn, or what it
    /// left running in the background.
    pub fn holds_restart(&self) -> bool {
        let s = self.shared.lock().unwrap();
        let busy = |a: &Agent| a.working || a.background;
        !s.exited && s.agent.as_ref().is_some_and(busy)
    }

    /// Whether subagents, commands or schedules went on when the agent's last turn ended.
    /// None without an agent, and during a turn: only the end of a turn says it.
    pub fn background(&self) -> Option<bool> {
        let s = self.shared.lock().unwrap();
        let agent = s.agent.as_ref().filter(|a| !s.exited && !a.working)?;
        Some(agent.background)
    }

    /// Marks an agent whose last turn was cut off when remora stopped. It counts as
    /// needing the user until the agent reports a new turn: looking at it does not
    /// finish the turn, and a resumed conversation does not continue on its own.
    pub fn mark_interrupted(&self) {
        let mut s = self.shared.lock().unwrap();
        s.agent = Some(Agent {
            working: false,
            need: Some(INTERRUPTED.into()),
            tool: None,
            background: false,
        });
    }

    /// Takes one agent hook event: the JSON Claude Code passes to a hook command.
    /// Anything unknown or malformed is ignored.
    pub fn hook(&self, json: &str) {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(json) else {
            return;
        };
        let text = |key: &str| event.get(key).and_then(|v| v.as_str()).map(str::to_string);
        let Some(name) = text("hook_event_name") else {
            return;
        };
        let now = self.clock.now();
        let mut s = self.shared.lock().unwrap();
        s.last_hook = Some(now);
        if let Some(id) = text("session_id") {
            if s.agent_id.as_deref() != Some(&id) {
                s.cost = None;
            }
            s.agent_id = Some(id);
        }
        if let Some(cwd) = text("cwd") {
            s.branch = git::branch_of(Path::new(&cwd)).or(s.stated_branch.clone());
            s.cwd = Some(cwd);
        }
        let added = event.get("worktrees_added").and_then(|v| v.as_array());
        s.spun_out.extend(
            added
                .into_iter()
                .flatten()
                .filter_map(|d| d.as_str())
                .map(PathBuf::from),
        );
        if event.get("pr_touched").and_then(|v| v.as_bool()) == Some(true) {
            s.pr_touched = true;
        }
        if name == "SessionEnd" {
            s.agent = None;
            if let Some(gone) = s.agent_id.take() {
                s.left = Some((gone, s.found_model.clone(), Instant::now()));
            }
            return;
        }
        let watched = s.watched();
        let mut finished = false;
        let agent = s.agent.get_or_insert(Agent {
            working: false,
            need: None,
            tool: None,
            background: false,
        });
        // Only a Stop says what runs in the background; it stays so until the next Stop.
        // Work that ends there usually wakes the agent: a new turn, and a new Stop. Known
        // limit: a turn cut off with Esc brings no Stop, so the flag can be stale either
        // way (see decision 97). It is not cleared on Esc: a restart that waits too long
        // is safe, one that cuts work off is not.
        if name == "Stop" {
            agent.background = event.get("background").is_some();
        }
        match name.as_str() {
            "UserPromptSubmit" => {
                agent.working = true;
                agent.need = None;
                agent.tool = None;
            }
            "PreToolUse" => {
                let tool = text("tool_name").unwrap_or_default();
                agent.working = true;
                agent.need = match tool.as_str() {
                    "AskUserQuestion" => Some("question".into()),
                    "ExitPlanMode" => Some("plan".into()),
                    _ => None,
                };
                agent.tool = Some(tool);
            }
            // The tool ran, so whatever was asked has been answered.
            "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" => {
                agent.working = true;
                agent.need = None;
            }
            "Notification" => match text("notification_type").as_deref() {
                // Claude Code sends this for a question or a plan too: the name from
                // the tool says more.
                Some("permission_prompt")
                    if !matches!(agent.need.as_deref(), Some("question" | "plan")) =>
                {
                    agent.need = Some(match &agent.tool {
                        Some(tool) => format!("permission: {tool}"),
                        None => "permission".into(),
                    });
                }
                Some("elicitation_dialog" | "agent_needs_input") => {
                    agent.need = Some("input".into());
                }
                _ => {}
            },
            "Stop" | "Interrupt" => {
                agent.working = false;
                agent.need = None;
                agent.tool = None;
                finished = name == "Stop";
            }
            "StopFailure" => {
                agent.working = false;
                agent.need = Some("stopped with an error".into());
            }
            _ => {}
        }
        if finished && !watched {
            s.unseen = true;
        }
    }

    /// The size, the bytes that rebuild the current screen, and everything after that.
    pub fn subscribe(&self) -> (u16, u16, Vec<u8>, Receiver<Msg>) {
        let mut s = self.shared.lock().unwrap();
        let (tx, rx) = channel();
        let screen = s.parser.screen();
        let (rows, cols) = screen.size();
        let mut state = screen.state_formatted().into_bytes();
        // The snapshot has no OSC 8 marks: without them a link like Claude Code's "PR #7"
        // would not open in the browser until the program drew it again (#143).
        state.extend(s.parser.callbacks().links.replay(screen));
        if s.exited {
            let _ = tx.send(Msg::Exited);
        } else {
            s.subs.push(tx);
        }
        (cols.get(), rows.get(), state, rx)
    }
}

fn finish(shared: &Mutex<Shared>, now: u64) {
    let mut s = shared.lock().unwrap();
    if !s.exited {
        s.exited = true;
        s.ended_at = Some(Instant::now());
        // Ended in front of the user just after they typed into it: they ended it, and
        // nothing is left to show. Otherwise it stays, so the user can read how it ended,
        // and it comes back at the next start until they close it (#189). A program of
        // its own (`remora -- COMMAND`) leaves in front of the user as before.
        let typed = s
            .typed_at
            .is_some_and(|at| now.saturating_sub(at) <= TYPED_BEFORE_END_MS);
        s.dismissed |= s.watched() && (typed || s.kind == Kind::Other);
        for tx in s.subs.drain(..) {
            let _ = tx.send(Msg::Exited);
        }
    }
}

/// True when input holds more than mouse and focus reports: what the user typed or
/// pasted. The terminal's own answers to a program's questions never pass here (`queries`
/// goes straight to the pty).
fn typed(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix(b"\x1b[<") {
            // SGR: digits and semicolons, then M or m.
            match after
                .iter()
                .position(|b| !(b.is_ascii_digit() || *b == b';'))
            {
                Some(end) if matches!(after[end], b'M' | b'm') => rest = &after[end + 1..],
                _ => return true,
            }
        } else if let Some(after) = rest.strip_prefix(b"\x1b[M") {
            // X10 or UTF-8: three characters, button, column and row.
            let text = String::from_utf8_lossy(after);
            let Some((i, c)) = text.char_indices().nth(2) else {
                return true;
            };
            let used = text[..i + c.len_utf8()].len();
            if text[..i + c.len_utf8()].contains('\u{fffd}') {
                // Default encoding: bytes above 127 that are no UTF-8.
                if after.len() < 3 {
                    return true;
                }
                rest = &after[3..];
            } else {
                rest = &after[used..];
            }
        } else if rest.starts_with(b"\x1b[I") || rest.starts_with(b"\x1b[O") {
            rest = &rest[3..];
        } else {
            return true;
        }
    }
    false
}

/// Answers the two questions programs (and the Windows pty itself) ask the terminal and
/// wait on: where the cursor is, and what kind of terminal this is.
fn queries(bytes: &[u8], screen: &vt100::Screen) -> Vec<u8> {
    let mut out = Vec::new();
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    if has(b"\x1b[6n") {
        let (row, col) = screen.cursor_position();
        out.extend_from_slice(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
    }
    if has(b"\x1b[c") || has(b"\x1b[0c") {
        out.extend_from_slice(b"\x1b[?62;22c");
    }
    out
}

/// The name of a program when a title is nothing but the path to it.
fn program_name(title: &str) -> Option<String> {
    let path = title.replace('\\', "/");
    let (_, file) = path.rsplit_once('/')?;
    let stem = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))?;
    Some(stem.to_string()).filter(|s| !s.is_empty() && !s.contains(' '))
}

impl Tile for Arc<Session> {
    fn title(&self) -> String {
        Session::title(self)
    }
    fn state(&self) -> State {
        Session::state(self)
    }
    fn note(&self) -> Option<String> {
        Session::note(self)
    }
    fn cost(&self) -> Option<Option<u64>> {
        Session::cost(self)
    }
    fn whole_screen(&self) -> bool {
        Session::whole_screen(self)
    }
    fn busy(&self) -> Option<u32> {
        Session::busy(self)
    }
    fn outside(&self) -> Option<u32> {
        Session::outside(self)
    }
    fn making(&self) -> Option<(String, u64)> {
        Session::making(self)
    }
    fn number(&self) -> Option<u8> {
        Session::number(self)
    }
    fn comes_back(&self) -> bool {
        Session::comes_back(self)
    }
    fn group(&self) -> Group {
        Session::group(self)
    }
    fn has_thread(&self) -> bool {
        let s = self.shared.lock().unwrap();
        s.pr.as_ref().is_some_and(|p| p.thread.is_some())
    }
    fn badge(&self) -> Option<Badge> {
        Session::badge(self)
    }
    fn short_badge(&self) -> Option<Badge> {
        Session::short_badge(self)
    }
    fn place(&self) -> Option<String> {
        Session::place(self)
    }
    fn grid(&self) -> (u16, u16) {
        Session::grid(self)
    }
    fn fixed_size(&self) -> bool {
        Session::fixed_size(self)
    }
    fn screen(&self, f: &mut dyn FnMut(&vt100::Screen)) {
        self.with_screen(|s| f(s));
    }
}

/// A badge with why a tile stays after it: `#19 merged · 3 uncommitted`.
fn with_kept(badge: Option<Badge>, kept: Option<&str>) -> Option<Badge> {
    let Some(kept) = kept else {
        return badge;
    };
    Some(match badge {
        Some(b) => Badge {
            text: format!("{} \u{b7} {kept}", b.text),
            ..b
        },
        None => Badge {
            text: kept.to_string(),
            tone: crate::board::Tone::Dim,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{program_name, Clock, Kind, Session, TYPED_BEFORE_END_MS};

    /// A shell in front of the user that `before` does something to and that then ends
    /// by itself; whether it left the board.
    fn leaves(before: impl FnOnce(&Session, &Clock)) -> bool {
        let clock = Clock::fixed();
        let s = Session::scripted(1, "shell", 40, 4, clock.clone());
        s.set_kind(Kind::Shell);
        s.set_watched(9, true);
        clock.set(1_000);
        before(&s, &clock);
        s.end();
        assert!(s.exited());
        s.dismissed()
    }

    #[test]
    fn a_program_ending_in_front_of_the_user_leaves_only_just_after_they_typed() {
        // #189: they typed `exit`, `/exit`, Ctrl+D or Ctrl+C, and it ended: it leaves.
        for keys in [&b"exit\r"[..], b"\x04", b"\x03", b"/exit\r"] {
            assert!(leaves(|s, c| {
                s.write(keys);
                c.set(1_000 + TYPED_BEFORE_END_MS);
            }));
        }
        // A paste counts as typing, bracketed or not.
        assert!(leaves(|s, _| s.write(b"\x1b[200~exit\r\x1b[201~")));
        // Nobody typed: it ended by itself, so it stays and says so.
        assert!(!leaves(|_, _| {}));
        // Typed, but 11 s before.
        assert!(!leaves(|s, c| {
            s.write(b"ls\r");
            c.set(1_000 + 11_000);
        }));
        // Only the mouse and the focus: wheel and clicks in SGR, X10 and UTF-8, focus in
        // and out, several in one write.
        assert!(!leaves(|s, _| {
            s.write(b"\x1b[<64;5;3M\x1b[<64;5;3M");
            s.write(b"\x1b[<0;12;4m");
            s.write(b"\x1b[M`!!");
            s.write(&[0x1b, b'[', b'M', 96, 200, 250]);
            s.write("\x1b[M`\u{100}!".as_bytes());
            s.write(b"\x1b[I\x1b[O");
        }));
        // A report with a key after it is typing.
        assert!(leaves(|s, _| s.write(b"\x1b[<64;5;3Mq")));
        // The terminal's own answers to a program's questions are not the user's: they
        // go to the program without passing `write`.
        assert!(!leaves(|s, _| s.feed(b"\x1b[6n\x1b[c")));
        // Not looking: it stays, typed or not.
        let s = Session::scripted(2, "shell", 40, 4, Clock::fixed());
        s.set_kind(Kind::Shell);
        s.write(b"exit\r");
        s.end();
        assert!(!s.dismissed());
    }

    #[test]
    fn a_program_of_its_own_still_leaves_when_it_ends_in_front_of_the_user() {
        // `remora -- COMMAND` ends with COMMAND, as before #189.
        assert!(leaves(|s, _| s.set_kind(Kind::Other)));
    }

    #[test]
    fn a_new_viewer_can_open_the_osc_8_links_already_on_screen() {
        let s = Session::scripted(1, "claude", 40, 4, Clock::fixed());
        s.feed(b"\x1b[2mmain \x1b]8;;https://example.com/pull/7\x1b\\PR #7\x1b]8;;\x1b\\\x1b[m");
        let (cols, rows, state, _rx) = s.subscribe();
        let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap();
        let links = crate::board::Links::default();
        let mut viewer = vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 0, links);
        viewer.process(&state);
        let url = crate::board::url_at(viewer.screen(), viewer.callbacks(), 0, 5);
        assert_eq!(url, s.link_at(0, 5), "as in the window");
        assert_eq!(url.as_deref(), Some("https://example.com/pull/7"));
        assert_eq!(viewer.screen().contents(), "main PR #7");
        assert_eq!(viewer.screen().cursor_position(), (0, 10));
    }

    #[test]
    fn an_editor_has_the_whole_screen_and_an_agent_never_does() {
        let s = Session::scripted(1, "shell", 40, 4, Clock::fixed());
        assert!(!s.whole_screen());
        s.feed(b"\x1b[?1049h\x1b[Hnotes.txt");
        assert!(s.whole_screen());
        // An agent may draw there too, and what it said last still counts.
        s.hook(r#"{"hook_event_name":"SessionStart","session_id":"one"}"#);
        assert!(!s.whole_screen());
        s.hook(r#"{"hook_event_name":"SessionEnd","session_id":"one"}"#);
        assert!(s.whole_screen());
        s.feed(b"\x1b[?1049l");
        assert!(!s.whole_screen());
    }

    #[test]
    fn a_title_that_is_only_a_program_path_is_cut_to_the_program() {
        let path = r"C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe";
        assert_eq!(program_name(path).as_deref(), Some("powershell"));
        assert_eq!(program_name("/usr/bin/tool.exe").as_deref(), Some("tool"));
        // Anything a program chose to say stays as it is.
        assert_eq!(program_name("billing: split invoices"), None);
        assert_eq!(program_name("~/src/shop"), None);
        assert_eq!(program_name(r"C:\tools\my notes.exe"), None);
    }
}
