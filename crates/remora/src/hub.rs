//! All sessions of the app, in the order the user sees them.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use crate::board::{Group, Parent, State};
use crate::git;
use crate::hooks;
use crate::session::{default_command, Clock, Kind, Saved, Session};
use serde_json::{json, Value};

mod removal;
mod worktrees;
pub use removal::{plan_lines, Plan as RemovalPlan, WORD as REMOVE_WORD};

/// Something only the window can do, asked for from outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    Focus(u32),
    Overview,
    Next,
}

pub struct Hub {
    sessions: Mutex<Vec<Arc<Session>>>,
    /// Terminals that left the list once their program ended, with where they stood and
    /// when it ended: a quit asked for soon after still saves them (#180).
    reaped: Mutex<Vec<(usize, Instant, Saved)>>,
    pub clock: Arc<Clock>,
    next_id: AtomicU32,
    wake: Arc<dyn Fn() + Send + Sync>,
    grid: Mutex<(u16, u16)>,
    /// Where agent hooks of this run write their events, one file per session.
    hook_dir: Option<PathBuf>,
    next_viewer: AtomicU32,
    /// How many browser views are open now.
    open_viewers: AtomicU32,
    /// True once a window shows this hub.
    has_window: AtomicBool,
    /// A terminal was started in this run, even one that is gone again.
    ran: AtomicBool,
    /// What the command line asked of the window; the window picks it up when woken.
    requests: Mutex<Vec<Request>>,
    /// What the user's team programs say (`docs/team-programs.md`).
    team: Mutex<crate::team::Team>,
    /// What a scenario says they say, in place of asking any.
    team_shown: Mutex<Option<crate::board::TeamView>>,
    /// The team programs are asked: their review states go to the terminals (#146).
    team_asked: AtomicBool,
    /// Terminals running a team program's login: once one ends, logins are read again.
    logins: Mutex<Vec<Arc<Session>>>,
    /// The folder remora was started in: its repository's worktrees get tiles.
    home: Option<PathBuf>,
    /// Worktrees the user hid for this run.
    hidden: Mutex<Vec<PathBuf>>,
    /// Worktrees whose last terminal the user closed, waiting for the git check that
    /// decides whether they leave the board (`settle_leaving`), with whether their pull
    /// request was merged.
    leaving: Mutex<Vec<(PathBuf, bool)>>,
    /// How long frames and output waiting for them took since the last log line.
    lag: Mutex<crate::resources::Lag>,
    /// remora's own load, a bucket a second, newest last (#87).
    load: Mutex<std::collections::VecDeque<crate::resources::Bucket>>,
    /// True while a window shows that chart: only then does a new second redraw it.
    pub meter_shown: std::sync::atomic::AtomicBool,
    /// Why a worktree stays on the board without a terminal, by group key, until its
    /// tile comes: `3 uncommitted`.
    kept: Mutex<HashMap<String, String>>,
    /// remora's own worktrees, by group key: made here, worked in from here, or brought
    /// in by the user. Only these get a tile (unless `all_worktrees`).
    own: Mutex<Vec<String>>,
    /// Where `own` is kept between runs.
    own_file: Mutex<Option<PathBuf>>,
    /// What the user chose a worktree to stand under, by group key: a group, or None for
    /// the top. Beats every rule of `tree`.
    choices: Mutex<HashMap<String, Option<String>>>,
    /// Where `choices` is kept between runs.
    choices_file: Mutex<Option<PathBuf>>,
    /// The order of the worktree bands as the user arranged them (`move_band`), by
    /// group key: the board as it was after the last move, with the bands that were not
    /// on it then kept in their places (`merged`). Until the first move it is empty, and
    /// the bands keep the order they came in.
    order: Mutex<Vec<String>>,
    /// Where `order` is kept between runs.
    order_file: Mutex<Option<PathBuf>>,
    /// True to give every worktree of the repository a tile, as remora once did.
    all_worktrees: AtomicBool,
    /// The worktrees of the repositories around that are not on the board, with branch.
    others: Mutex<Vec<(PathBuf, Option<String>)>>,
    /// The user's launchers: read again from this file each time, so an edit counts at
    /// once; without a file (a scenario), the list given.
    launchers_file: Mutex<Option<PathBuf>>,
    launchers: Mutex<Vec<crate::board::Launcher>>,
    /// Each launchers file read: its time and size then, and what it held.
    #[allow(clippy::type_complexity)]
    launchers_seen: Mutex<
        HashMap<
            PathBuf,
            (
                Option<(Option<std::time::SystemTime>, u64)>,
                Vec<crate::board::Launcher>,
            ),
        >,
    >,
    /// What `default` means in each worktree on the board, by group key, as found when a
    /// picker last opened (`resolve_default_models`).
    default_models: Mutex<crate::board::Defaults>,
    /// True to look in Claude Code's files for it: only with real worktrees
    /// (`watch_places`), never for a scenario's made-up folders.
    models_from_files: AtomicBool,
    /// A scenario's made-up answer for every worktree.
    scripted_model: Mutex<Option<crate::model::Resolved>>,
    /// True once remora is closing: the saved list stays as it is.
    frozen: AtomicBool,
    /// True once a restart is decided: no terminal starts any more (#174).
    restarting: AtomicBool,
    /// True once quitting is decided: no terminal starts any more either (#180).
    quitting: AtomicBool,
    /// Where `persist` writes.
    save_file: Mutex<Option<PathBuf>>,
    /// Where a run without a saved list (`--fresh`, `-- COMMAND`) hands its terminals to
    /// the remora a restart starts (#186). Never together with `save_file`.
    handover_file: Mutex<Option<PathBuf>>,
    /// Why the terminals could not be handed over: a restart taken back, or a start
    /// that found nothing to pick up. In the header until a key or the next restart.
    handover_note: Mutex<Option<String>>,
    /// Which worktree came from which, by folder.
    parents: Mutex<HashMap<String, String>>,
    parents_file: Mutex<Option<PathBuf>>,
    /// Set in tests: the program to start as Claude Code, or none at all.
    agent_program: Mutex<Option<Option<Vec<String>>>>,
    /// A restart the user asked for: `Some(true)` waits until no agent is in a turn and
    /// the user is not busy in remora itself.
    restart: Mutex<Option<bool>>,
    /// The user in remora itself: when they last pressed a key or clicked (clock ms), and
    /// who has one of remora's own lines (`a`, `w`, `l`, find, parent) open: the window
    /// as 0, a browser view as its viewer number.
    activity: Mutex<(Option<u64>, std::collections::HashSet<u32>)>,
    /// When the warning before a restart when idle began; None while it has not.
    countdown: Mutex<Option<u64>>,
    /// What is known about a newer remora in its source checkout.
    update: Mutex<Update>,
    /// Set while an outside address is set but its door is shut (`server.rs`).
    outside_off: Mutex<bool>,
    /// The checkout an update pulls and builds. Only a real run sets it (`watch_updates`):
    /// a scenario or a test must never touch the checkout it was built from.
    update_source: Mutex<Option<PathBuf>>,
    /// The folders of worktrees that `start_worktree` is still making, or could not
    /// make. Their tiles stay until the user closes them; nobody starts a terminal there.
    making: Mutex<Vec<PathBuf>>,
    /// Of those, the ones that could not be made: their tiles say why.
    unmade: Mutex<Vec<PathBuf>>,
    /// How each worktree `start_worktree` began came out: the terminal's id, or why
    /// not. For `ctl worktree`, which waits for it (`await_worktree`).
    made: Mutex<HashMap<PathBuf, Result<u32, String>>>,
    /// The plan to remove a worktree that the window has open, and its removal (#170).
    removal: Mutex<Option<removal::Removal>>,
    /// Counts the plans opened: a worker of an older one changes nothing.
    removal_gen: std::sync::atomic::AtomicU64,
    /// The folders of worktrees being removed: nothing starts there meanwhile.
    removing: Mutex<Vec<PathBuf>>,
    /// Since when (the clock's ms) a removal holds its folder: a restart waits, and the
    /// header says for what and how long.
    removing_since: Mutex<Option<u64>>,
    /// The worktrees `start_worktree` makes and starts a terminal in, with since when (the
    /// clock's ms), until the terminal is in the list or the worktree could not be made: a
    /// restart waits for them, at most `RESTART_MAKE_WAIT_MS` (#179).
    starting: Mutex<Vec<(PathBuf, u64)>>,
    /// What the last removal the window asked for came to, until it is said.
    removal_said: Mutex<Option<String>>,
    /// Plans a scenario states, by folder: used in place of what git would say.
    staged_removals: Mutex<HashMap<PathBuf, (RemovalPlan, git::Sizes)>>,
    /// Where Claude Code keeps a file for each session it runs (`sessions/PID.json`):
    /// a removal refuses a folder one works in (#171 M5). None when there is no home.
    agent_sessions: Mutex<Option<PathBuf>>,
    /// Held by a terminal from its check until it is in the list, and by a removal to
    /// claim its folder: each sees the other (#171 S7).
    spawn_gate: std::sync::RwLock<()>,
    /// The list of worktrees that could go, while it is open (#170 step 2).
    listing: Mutex<Option<worktrees::Listing>>,
    listing_gen: std::sync::atomic::AtomicU64,
    /// Where Claude Code keeps its conversations, by folder: when one was last written
    /// counts as activity. None in tests.
    agent_projects: Mutex<Option<PathBuf>>,
    /// The list a scenario states, used in place of what git would say.
    staged_list: Mutex<Option<crate::board::WorktreesView>>,
}

/// Where updating this remora from its source checkout stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Update {
    /// Nothing known: up to date, not looked yet, or not built from a checkout.
    #[default]
    None,
    /// The branch upstream has this many commits this remora was not built from.
    Behind(usize),
    /// An update runs; what it does now.
    Running(String),
    /// Pulled and built: a restart runs this commit (short id).
    Ready(String),
    /// The update stopped; why.
    Failed(String),
    /// Built by itself (auto update): restarts into this commit once no agent is in a turn.
    Waiting(String),
    /// Auto update is on but must not run now; why.
    Paused(String),
}

impl Update {
    /// The few words the overview's header shows, if any.
    pub fn note(&self) -> Option<String> {
        match self {
            Update::None | Update::Behind(0) => None,
            Update::Behind(1) => Some("1 new commit for remora: remora update".into()),
            Update::Behind(n) => Some(format!("{n} new commits for remora: remora update")),
            Update::Running(doing) => Some(format!("updating remora: {doing}")),
            Update::Ready(commit) => Some(format!("remora {commit} is built: remora ctl restart")),
            Update::Waiting(commit) => Some(waiting_note(commit, 0)),
            Update::Paused(why) => Some(format!("auto update paused: {why}")),
            Update::Failed(why) => Some(format!(
                "update failed: {}",
                why.lines().next().unwrap_or("")
            )),
        }
    }

    /// Whether `note` is one of the notes of this update while it waits (`waiting_note`).
    /// The header switches between them as turns and background work come and go; that
    /// is no news.
    pub fn waits_with(&self, note: &str) -> bool {
        match self {
            Update::Waiting(commit) => note.starts_with(&format!("remora {commit} is built: ")),
            _ => false,
        }
    }
}

/// What the header says while an update built by itself waits for a restart: when idle,
/// or, when no agent is in a turn, for the work that `background` terminals left running.
fn waiting_note(commit: &str, background: usize) -> String {
    let what = match background {
        0 => "restart when idle".to_string(),
        1 => "waits for background work (1 terminal)".to_string(),
        n => format!("waits for background work ({n} terminals)"),
    };
    format!("remora {commit} is built: {what}")
}

impl Hub {
    /// `wake` runs (on any thread) whenever a session changed.
    pub fn new(clock: Arc<Clock>, wake: impl Fn() + Send + Sync + 'static) -> Arc<Hub> {
        Hub::build(clock, wake, None)
    }

    /// Like `new`, and also listens for agent hook events of the terminals it starts.
    pub fn with_hooks(clock: Arc<Clock>, wake: impl Fn() + Send + Sync + 'static) -> Arc<Hub> {
        // One folder per hub: `cleanup` takes it away, and must not take another's.
        static HUBS: AtomicU32 = AtomicU32::new(0);
        let n = HUBS.fetch_add(1, Ordering::Relaxed);
        let name = format!("remora-{}-{n}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let dir = std::fs::create_dir_all(&dir).ok().map(|_| dir);
        let hub = Hub::build(clock, wake, dir);
        if hub.hook_dir.is_some() {
            let weak = Arc::downgrade(&hub);
            std::thread::spawn(move || tail_hooks(weak));
        }
        hub
    }

    /// Starts giving the worktrees around remora their tiles and looking up their pull
    /// requests. Not for scripted sessions, whose folders are made up.
    pub fn watch_places(self: &Arc<Hub>) {
        self.models_from_files.store(true, Ordering::Relaxed);
        if let Ok(dir) = crate::server::state_dir() {
            let _ = std::fs::create_dir_all(&dir);
            self.load_parents(dir.join("worktrees.json"));
            self.load_own(dir.join("own-worktrees.json"));
            self.load_choices(dir.join("parent-choices.json"));
            self.load_order(dir.join("board-order.json"));
            *self.launchers_file.lock().unwrap() = Some(dir.join("launchers.json"));
            self.watch_team(dir.clone());
            self.watch_resources(dir.join("remora.log"));
        }
        let weak = Arc::downgrade(self);
        let home = self.home.clone();
        std::thread::spawn(move || watch_worktrees(weak, home));
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || watch_prs(weak, git::fetch_pr));
    }

    /// Writes what remora uses to `file` once a minute (`resources`): memory, CPU, the
    /// terminals that run and the processes below remora.
    fn watch_resources(self: &Arc<Hub>, file: PathBuf) {
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || {
            let Some(mut meter) = crate::resources::Meter::new() else {
                return;
            };
            use crate::resources::{self as res, p95};
            let mut log = res::Log::open(&file, res::KEEP_LINES);
            let mut busy = res::Busy::default();
            // What the minute's line says about lag: everything since the last line.
            let (mut frames, mut paints) = (Vec::new(), Vec::new());
            for tick in 1u64.. {
                std::thread::sleep(Duration::from_secs(1));
                let Some(hub) = weak.upgrade() else {
                    return;
                };
                let (f, mut p) = hub.lag.lock().unwrap().take();
                let bucket = meter.own().map(|(cpu, rss_mb)| res::Bucket {
                    cpu,
                    rss_mb,
                    paint_ms: p95(&mut p.clone()),
                });
                frames.extend(f);
                paints.append(&mut p);
                if let Some(bucket) = bucket {
                    hub.push_load(bucket);
                }
                let mut woke = hub.meter_shown.load(std::sync::atomic::Ordering::Relaxed);
                if tick % res::TREE_EVERY_SECS == 0 {
                    woke = hub.measure_busy(&mut meter, &mut busy, tick) || woke;
                }
                if woke {
                    hub.wake();
                }
                if tick % res::EVERY_SECS != 0 {
                    continue;
                }
                let terminals = hub
                    .list()
                    .iter()
                    .filter(|s| !s.dormant && !s.exited())
                    .count();
                drop(hub);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                if let Some(mut sample) = meter.sample(terminals) {
                    sample.frame_p95_ms = p95(&mut std::mem::take(&mut frames));
                    sample.paint_p95_ms = p95(&mut std::mem::take(&mut paints));
                    let _ = log.append(&res::line(now, &sample));
                }
            }
        });
    }

    /// What each terminal's processes burn, for the `busy` word: true when a tile's word
    /// changed. `now` counts seconds.
    fn measure_busy(
        &self,
        meter: &mut crate::resources::Meter,
        busy: &mut crate::resources::Busy,
        now: u64,
    ) -> bool {
        let procs = meter.all_cpu();
        let sessions = self.list();
        let live: Vec<&Arc<Session>> = sessions
            .iter()
            .filter(|s| !s.dormant && !s.exited())
            .collect();
        busy.keep(&live.iter().map(|s| s.id).collect::<Vec<_>>());
        let mut changed = false;
        for s in live {
            let cpu = s
                .pid()
                .map_or(0.0, |pid| crate::resources::tree_cpu(pid, &procs));
            changed |= s.set_busy(busy.take(s.id, cpu, now));
        }
        changed
    }

    /// One more second of remora's own load; the oldest gives way past two minutes.
    pub fn push_load(&self, bucket: crate::resources::Bucket) {
        let mut load = self.load.lock().unwrap();
        load.push_back(bucket);
        while load.len() > crate::resources::RING {
            load.pop_front();
        }
    }

    /// The small chart of remora's own load, for the end of the bottom line.
    pub fn meter(&self) -> Option<crate::board::Meter> {
        crate::resources::meter_view(&self.load.lock().unwrap())
    }

    /// A frame was drawn, taking `ms`: output that waited for it counts as painted.
    pub fn frame_drawn(&self, ms: f32) {
        let now = std::time::Instant::now();
        let mut lag = self.lag.lock().unwrap();
        lag.frame(ms);
        for s in self.list() {
            if let Some(since) = s.take_unpainted() {
                lag.paint(now.duration_since(since).as_secs_f32() * 1000.0);
            }
        }
    }

    /// True when no terminal is left: only tiles that offer to start one, or nothing.
    pub fn deserted(&self) -> bool {
        self.list().iter().all(|s| s.dormant)
    }

    /// True when nothing runs any more and nobody can look: every terminal has ended
    /// or is a tile without one, and no browser view is open. An ended terminal stays
    /// on the board so its last words can be read, but with no view open there is
    /// nobody to read them, so `remora serve` ends here.
    pub fn done_unwatched(&self) -> bool {
        self.open_viewers.load(Ordering::Relaxed) == 0
            && self.list().iter().all(|s| s.dormant || s.exited())
    }

    fn build(
        clock: Arc<Clock>,
        wake: impl Fn() + Send + Sync + 'static,
        hook_dir: Option<PathBuf>,
    ) -> Arc<Hub> {
        Arc::new(Hub {
            sessions: Mutex::new(Vec::new()),
            reaped: Mutex::new(Vec::new()),
            clock,
            next_id: AtomicU32::new(1),
            wake: Arc::new(wake),
            grid: Mutex::new((100, 30)),
            hook_dir,
            next_viewer: AtomicU32::new(1),
            open_viewers: AtomicU32::new(0),
            has_window: AtomicBool::new(false),
            ran: AtomicBool::new(false),
            requests: Mutex::new(Vec::new()),
            team: Mutex::new(crate::team::Team::default()),
            team_shown: Mutex::new(None),
            team_asked: AtomicBool::new(false),
            logins: Mutex::new(Vec::new()),
            home: std::env::current_dir().ok(),
            hidden: Mutex::new(Vec::new()),
            leaving: Mutex::new(Vec::new()),
            lag: Mutex::new(crate::resources::Lag::default()),
            load: Mutex::new(std::collections::VecDeque::new()),
            meter_shown: std::sync::atomic::AtomicBool::new(false),
            kept: Mutex::new(HashMap::new()),
            own: Mutex::new(Vec::new()),
            own_file: Mutex::new(None),
            choices: Mutex::new(HashMap::new()),
            choices_file: Mutex::new(None),
            order: Mutex::new(Vec::new()),
            order_file: Mutex::new(None),
            all_worktrees: AtomicBool::new(false),
            others: Mutex::new(Vec::new()),
            launchers_file: Mutex::new(None),
            launchers: Mutex::new(Vec::new()),
            launchers_seen: Mutex::new(HashMap::new()),
            default_models: Mutex::new(HashMap::new()),
            models_from_files: AtomicBool::new(false),
            scripted_model: Mutex::new(None),
            frozen: AtomicBool::new(false),
            restarting: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            save_file: Mutex::new(None),
            handover_file: Mutex::new(None),
            handover_note: Mutex::new(None),
            parents: Mutex::new(HashMap::new()),
            parents_file: Mutex::new(None),
            agent_program: Mutex::new(None),
            restart: Mutex::new(None),
            activity: Mutex::new((None, std::collections::HashSet::new())),
            countdown: Mutex::new(None),
            update: Mutex::new(Update::None),
            outside_off: Mutex::new(false),
            update_source: Mutex::new(None),
            making: Mutex::new(Vec::new()),
            unmade: Mutex::new(Vec::new()),
            made: Mutex::new(HashMap::new()),
            removal: Mutex::new(None),
            removal_gen: std::sync::atomic::AtomicU64::new(0),
            removing: Mutex::new(Vec::new()),
            removing_since: Mutex::new(None),
            starting: Mutex::new(Vec::new()),
            removal_said: Mutex::new(None),
            staged_removals: Mutex::new(HashMap::new()),
            // Tests never look at this machine's Claude Code; one that needs it sets it.
            agent_sessions: Mutex::new(match cfg!(test) {
                true => None,
                false => hooks::claude_dir().map(|d| d.join("sessions")),
            }),
            spawn_gate: std::sync::RwLock::new(()),
            listing: Mutex::new(None),
            listing_gen: std::sync::atomic::AtomicU64::new(0),
            agent_projects: Mutex::new(match cfg!(test) {
                true => None,
                false => hooks::claude_dir().map(|d| d.join("projects")),
            }),
            staged_list: Mutex::new(None),
        })
    }

    /// Makes a new worktree with a new branch of this name, coming from the worktree
    /// around `from` (or around where remora started), and starts work in it: Claude
    /// Code with the prompt, or a shell when there is none. The worktree goes beside the
    /// repository, into `<repository>-wt/<name>`. Waits for git: see `start_worktree`
    /// for the window.
    pub fn new_worktree(
        &self,
        from: Option<&Path>,
        name: &str,
        prompt: Option<&str>,
        model: Option<&str>,
        from_base: crate::board::Base,
    ) -> Result<Arc<Session>, String> {
        if let Some(why) = self.refusal() {
            return Err(why.into());
        }
        let plan = self.plan_worktree(from, name, from_base)?;
        make_worktree(&plan)?;
        self.mark_own(&plan.dir);
        // It stands under the worktree it was made off, the main one too.
        self.set_parent(&plan.dir, &plan.parent);
        // The worktree is made either way; should its terminal fail to start, the watcher
        // shows it as a bare one.
        match prompt {
            Some(prompt) => self.spawn_agent_with(Some(&plan.dir), None, Some(prompt), model),
            None => self.spawn(&[], Some(&plan.dir)),
        }
    }

    /// The same without waiting for git, which can take seconds in a big repository or
    /// over a slow network: the tile of the new worktree is there at once and says what
    /// happens, git runs on a thread of its own, and the terminal takes the tile's place
    /// when the worktree is there. What git refuses shows in the tile. Only a name that
    /// cannot be, or a folder that is already there, is an error here.
    pub fn start_worktree(
        self: &Arc<Self>,
        from: Option<&Path>,
        name: &str,
        prompt: Option<&str>,
        model: Option<&str>,
        from_base: crate::board::Base,
    ) -> Result<Arc<Session>, String> {
        let plan = self.plan_worktree(from, name, from_base)?;
        {
            // Under the gate: a restart is either decided before, and this is refused, or
            // it sees this worktree and waits for it (#179).
            let _gate = self.spawn_gate.read().unwrap();
            if let Some(why) = self.refusal() {
                return Err(why.into());
            }
            let since = self.clock.now();
            self.starting
                .lock()
                .unwrap()
                .push((plan.dir.clone(), since));
        }
        self.making.lock().unwrap().push(plan.dir.clone());
        // Before the tile, so that it stands where the terminal will.
        self.mark_own(&plan.dir);
        self.set_parent(&plan.dir, &plan.parent);
        let tile = self.add_dormant(&plan.dir, Some(name));
        let doing = match plan.from_base {
            crate::board::Base::Origin => "fetching origin, then making the worktree",
            _ => "making the worktree",
        };
        tile.feed(tile_text(&plan.dir, name, &format!("\x1b[2m{doing}\u{2026}\x1b[0m")).as_bytes());
        tile.set_making(Some(match plan.from_base {
            crate::board::Base::Origin => STEP_FETCH,
            _ => STEP_MAKE,
        }));
        self.made.lock().unwrap().remove(&plan.dir);
        // A sign of life: the time on the tile moves while git runs (#112).
        let ticker = Arc::downgrade(self);
        let tile_id = tile.id;
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            let Some(hub) = ticker.upgrade() else {
                return;
            };
            let busy = hub.get(tile_id).is_some_and(|t| t.making().is_some());
            if !busy {
                return;
            }
            hub.wake();
        });
        let hub = self.clone();
        let (id, name) = (tile.id, name.to_string());
        let (prompt, model) = (prompt.map(str::to_string), model.map(str::to_string));
        std::thread::spawn(move || {
            // However this ends, a restart no longer waits for it.
            struct Started(Arc<Hub>, PathBuf);
            impl Drop for Started {
                fn drop(&mut self) {
                    self.0
                        .starting
                        .lock()
                        .unwrap()
                        .retain(|(d, _)| *d != self.1);
                    self.0.wake();
                }
            }
            let _started = Started(hub.clone(), plan.dir.clone());
            let step = |s: &str| {
                if let Some(t) = hub.get(id) {
                    t.set_making(Some(s));
                }
                hub.wake();
            };
            let made = make_worktree_with(&plan, step);
            // Closed while git ran: nothing starts there, and nothing is said.
            let tile = hub.get(id).filter(|s| !s.dismissed());
            if made.is_ok() {
                step(STEP_START);
            }
            let outcome = match made {
                Ok(()) => {
                    hub.making.lock().unwrap().retain(|d| *d != plan.dir);
                    hub.wake_dormant_with(id, prompt.is_some(), prompt.as_deref(), model.as_deref())
                        .map(|s| s.id)
                        .map_err(|e| format!("the worktree is there, but: {e}"))
                }
                Err(e) => {
                    match tile.is_none() {
                        true => hub.making.lock().unwrap().retain(|d| *d != plan.dir),
                        false => hub.unmade.lock().unwrap().push(plan.dir.clone()),
                    }
                    Err(format!("could not make it: {e}"))
                }
            };
            if let Some(tile) = &tile {
                tile.set_making(None);
            }
            // The tile stays, with the reason, until the user closes it.
            if let (Some(tile), Err(e)) = (&tile, &outcome) {
                let said = format!("\x1b[31m{e}\x1b[0m\r\n\r\n  \x1b[1mx\x1b[0m hide");
                tile.feed(tile_text(&plan.dir, &name, &said).as_bytes());
            }
            hub.made.lock().unwrap().insert(plan.dir.clone(), outcome);
            hub.wake();
        });
        Ok(tile)
    }

    /// Waits until the worktree `start_worktree` began in `dir` is made and its terminal
    /// started, at most `limit`: the terminal, or why there is none.
    pub fn await_worktree(&self, dir: &Path, limit: Duration) -> Result<Arc<Session>, String> {
        let deadline = std::time::Instant::now() + limit;
        loop {
            if let Some(outcome) = self.made.lock().unwrap().remove(dir) {
                return outcome.and_then(|id| self.get(id).ok_or("it ended at once".into()));
            }
            if std::time::Instant::now() >= deadline {
                return Err("still being made: see its tile".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Checks a new worktree before git is asked: the name, the repository, and where it
    /// goes. Quick: it runs no git command that writes or goes to the network.
    fn plan_worktree(
        &self,
        from: Option<&Path>,
        name: &str,
        from_base: crate::board::Base,
    ) -> Result<WorktreePlan, String> {
        use crate::board::Base;
        let fine = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
        if name.is_empty() || name.starts_with(['-', '/', '.']) || !name.chars().all(fine) {
            return Err(format!(
                "\"{name}\" cannot name a branch: letters, digits, - _ . / only"
            ));
        }
        let base = from
            .or(self.home.as_deref())
            .and_then(git::worktree_of)
            .ok_or("not inside a git repository")?;
        let main = git::worktrees(&base)
            .into_iter()
            .next()
            .unwrap_or(base.clone());
        let repo = main
            .file_name()
            .ok_or("the repository has no folder name")?;
        let home = main.with_file_name(format!("{}-wt", repo.to_string_lossy()));
        let dir = home.join(name.replace('/', "-"));
        if dir.exists() || self.making.lock().unwrap().contains(&dir) {
            return Err(format!("{} is already there", dir.display()));
        }
        // What it comes off from, and so what it stands under on the board.
        let parent = match from_base {
            Base::Here => base,
            Base::Main | Base::Origin => main.clone(),
        };
        Ok(WorktreePlan {
            branch: name.to_string(),
            dir,
            parent,
            main,
            from_base,
        })
    }

    /// Keeps which worktree came from which, for the next run.
    fn save_parents(&self) {
        let Some(file) = self.parents_file.lock().unwrap().clone() else {
            return;
        };
        let parents = self.parents.lock().unwrap();
        let _ = std::fs::write(file, json!(&*parents).to_string());
    }

    /// Reads which worktree came from which, and keeps the file for later changes. A
    /// worktree whose folder is gone is forgotten; a file that is missing or broken
    /// means no parents, and no error.
    pub fn load_parents(&self, file: PathBuf) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) {
            let mut parents = self.parents.lock().unwrap();
            for (child, parent) in map {
                if let Some(parent) = parent.as_str().filter(|_| Path::new(&child).is_dir()) {
                    // Keys written before they went through links (#94) count too.
                    parents.insert(group_key(Path::new(&child)), group_key(Path::new(parent)));
                }
            }
        }
        *self.parents_file.lock().unwrap() = Some(file);
        self.save_parents();
    }

    /// Reads which worktrees are remora's own, and keeps the file for later changes. The
    /// worktrees remora made before it kept this list count too: those it noted as
    /// coming from another. A folder that is gone is forgotten, as for parents.
    pub fn load_own(&self, file: PathBuf) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let mut own: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
        for child in self.parents.lock().unwrap().keys() {
            if !own.contains(child) {
                own.push(child.clone());
            }
        }
        own.retain(|dir| Path::new(dir).is_dir());
        let own = own.iter().fold(Vec::new(), |mut all: Vec<String>, d| {
            let key = group_key(Path::new(d));
            if !all.contains(&key) {
                all.push(key);
            }
            all
        });
        *self.own.lock().unwrap() = own;
        *self.own_file.lock().unwrap() = Some(file);
        self.save_own();
    }

    fn save_own(&self) {
        let Some(file) = self.own_file.lock().unwrap().clone() else {
            return;
        };
        let own = self.own.lock().unwrap();
        let _ = std::fs::write(file, json!(&*own).to_string());
    }

    /// Counts a worktree as remora's own from now on, this run and the next.
    pub fn mark_own(&self, dir: &Path) {
        let key = group_key(dir);
        let mut own = self.own.lock().unwrap();
        if own.contains(&key) {
            return;
        }
        own.push(key);
        drop(own);
        self.save_own();
    }

    fn is_own(&self, dir: &Path) -> bool {
        self.all_worktrees.load(Ordering::Relaxed)
            || self.own.lock().unwrap().contains(&group_key(dir))
    }

    /// Gives every worktree of the repository a tile, not only remora's own.
    pub fn set_all_worktrees(&self, all: bool) {
        self.all_worktrees.store(all, Ordering::Relaxed);
    }

    /// The worktrees around that are not on the board, with their branch.
    pub fn others(&self) -> Vec<(PathBuf, Option<String>)> {
        self.others.lock().unwrap().clone()
    }

    /// The launchers for `l`: the user's own (a missing or broken file gives none), then
    /// those in `.remora/launchers.json` of each worktree on the board, marked with its
    /// group key. Each file is read again only when it changed, since this is asked for
    /// on every frame.
    pub fn launchers(&self) -> Vec<crate::board::Launcher> {
        use crate::board::Launcher;
        let mut all = match self.launchers_file.lock().unwrap().clone() {
            Some(file) => self.read_launchers(&file),
            None => self.launchers.lock().unwrap().clone(),
        };
        let mut seen = std::collections::HashSet::new();
        for dir in self.list().iter().filter_map(|s| s.group_dir()) {
            let key = group_key(&dir);
            if !seen.insert(key.clone()) {
                continue;
            }
            let theirs = self.read_launchers(&dir.join(".remora").join("launchers.json"));
            // Someone else's text, shown whole before it starts anything: kept short
            // enough to read.
            let theirs = theirs
                .into_iter()
                .filter(|l| l.prompt.chars().count() <= REPO_PROMPT);
            all.extend(theirs.map(|l| Launcher {
                repo: Some(key.clone()),
                ..l
            }));
        }
        all
    }

    /// One launchers file, from the cache while its time and size are the same.
    fn read_launchers(&self, file: &Path) -> Vec<crate::board::Launcher> {
        let stamp = std::fs::metadata(file)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        let mut cache = self.launchers_seen.lock().unwrap();
        if let Some((at, launchers)) = cache.get(file) {
            if *at == stamp {
                return launchers.clone();
            }
        }
        let launchers: Vec<crate::board::Launcher> = std::fs::read_to_string(file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .map(|v| crate::board::Launcher::parse_all(&v))
            .unwrap_or_default()
            .into_iter()
            // Where a launcher comes from is remora's to say, not the file's.
            .map(|l| crate::board::Launcher { repo: None, ..l })
            .collect();
        cache.insert(file.to_path_buf(), (stamp, launchers.clone()));
        launchers
    }

    /// Sets the user's launchers; for scenarios and tests, which have no state folder.
    pub fn set_launchers(&self, launchers: Vec<crate::board::Launcher>) {
        *self.launchers.lock().unwrap() = launchers;
    }

    /// Finds again what `default` means in each worktree on the board (`model::resolve`):
    /// when a picker opens, not on every frame. With a scenario its made-up answer;
    /// without files to look in (a test) nothing, and `default` stands alone.
    pub fn resolve_default_models(&self) {
        let found = match self.scripted_model.lock().unwrap().clone() {
            Some(r) => self
                .keys()
                .into_iter()
                .map(|k| (k, [r.label(), r.label()]))
                .collect(),
            None if self.models_from_files.load(Ordering::Relaxed) => {
                let env = std::env::var("ANTHROPIC_MODEL").ok();
                self.models_in(env.as_deref(), hooks::claude_dir().as_deref())
            }
            None => HashMap::new(),
        };
        *self.default_models.lock().unwrap() = found;
    }

    /// The group keys of the board.
    fn keys(&self) -> HashSet<String> {
        let list = self.list();
        crate::board::items(&list)
            .into_iter()
            .map(|i| i.group.key)
            .collect()
    }

    /// What `default` means in each worktree on the board and in a new worktree off it,
    /// with `env` for `ANTHROPIC_MODEL` and `claude` for Claude Code's own folder.
    fn models_in(&self, env: Option<&str>, claude: Option<&Path>) -> crate::board::Defaults {
        // The newest conversation: read once for all worktrees, and only if one needs it.
        let mut seen: Option<Option<String>> = None;
        let mut last = || {
            seen.get_or_insert_with(|| {
                claude.and_then(|c| crate::model::last_model(&c.join("projects")))
            })
            .clone()
        };
        let mut found = HashMap::new();
        for key in self.keys() {
            // A terminal outside every worktree has the empty key.
            let tree = (!key.is_empty()).then(|| PathBuf::from(&key));
            let mut at =
                |local| crate::model::resolve(env, tree.as_deref(), local, claude, &mut last);
            // A new worktree gets the tracked `settings.json`, not `settings.local.json`.
            found.insert(key, [at(true).label(), at(false).label()]);
        }
        found
    }

    /// What `default` means, by group key, as last found (`resolve_default_models`).
    pub fn default_models(&self) -> crate::board::Defaults {
        self.default_models.lock().unwrap().clone()
    }

    /// Sets what `default` means everywhere; for scenarios, whose folders are made up.
    pub fn set_default_model(&self, model: Option<crate::model::Resolved>) {
        *self.scripted_model.lock().unwrap() = model;
    }

    /// Sets the worktrees off the board; for scenarios, whose folders are made up.
    pub fn set_others(&self, others: Vec<(PathBuf, Option<String>)>) {
        *self.others.lock().unwrap() = others;
    }
    /// Puts a worktree off the board on it, for good: its tile, selected by the caller.
    /// `key` is its group key.
    pub fn bring_in(&self, key: &str) -> Option<Arc<Session>> {
        let (dir, branch) = {
            let mut others = self.others.lock().unwrap();
            let i = others.iter().position(|(d, _)| group_key(d) == key)?;
            others.remove(i)
        };
        self.mark_own(&dir);
        self.hidden
            .lock()
            .unwrap()
            .retain(|d| !git::same_dir(d, &dir));
        Some(self.add_dormant(&dir, branch.as_deref()))
    }

    /// Reads what the user chose worktrees to stand under. A worktree whose folder is
    /// gone is forgotten; a missing or broken file means no choices.
    pub fn load_choices(&self, file: PathBuf) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) {
            let mut choices = self.choices.lock().unwrap();
            for (child, parent) in map {
                if Path::new(&child).is_dir() {
                    choices.insert(child, parent.as_str().map(str::to_string));
                }
            }
        }
        *self.choices_file.lock().unwrap() = Some(file);
    }

    /// The user's choice of what the group `child` stands under. Refuses a group that
    /// stands under `child`, which would make a loop.
    pub fn choose_parent(&self, child: &str, choice: Parent) -> Result<(), String> {
        let keys = self.group_keys();
        if !keys.iter().any(|k| k == child) {
            return Err("no such worktree on the board".into());
        }
        let parent = match choice {
            Parent::Automatic => {
                self.choices.lock().unwrap().remove(child);
                self.after_choice();
                return Ok(());
            }
            Parent::None => None,
            Parent::Group(group) => {
                if !keys.contains(&group) || group == child {
                    return Err("no such worktree to stand under".into());
                }
                let order = tree(
                    &keys,
                    &self.parents.lock().unwrap(),
                    &self.choices.lock().unwrap(),
                );
                if below(&order, child).contains(&group) {
                    return Err(format!(
                        "{} stands under {}: that would make a loop",
                        group.rsplit('/').next().unwrap_or(""),
                        child.rsplit('/').next().unwrap_or("")
                    ));
                }
                Some(group)
            }
        };
        self.choices
            .lock()
            .unwrap()
            .insert(child.to_string(), parent);
        self.after_choice();
        Ok(())
    }

    fn after_choice(&self) {
        if let Some(file) = self.choices_file.lock().unwrap().clone() {
            let choices = self.choices.lock().unwrap();
            let _ = std::fs::write(file, json!(&*choices).to_string());
        }
        self.regroup();
        self.wake();
    }

    /// Reads the order the user gave the worktree bands. A worktree whose folder is gone
    /// drops out; a missing or broken file means the order they appear in, and no error.
    pub fn load_order(&self, file: PathBuf) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let keys: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
        let mut order: Vec<String> = Vec::new();
        for key in keys {
            // The empty key: the terminals outside every worktree ("elsewhere").
            let key = match key.is_empty() {
                true => key,
                false if Path::new(&key).is_dir() => group_key(Path::new(&key)),
                false => continue,
            };
            if !order.contains(&key) {
                order.push(key);
            }
        }
        *self.order.lock().unwrap() = order;
        *self.order_file.lock().unwrap() = Some(file);
        self.regroup();
    }

    fn save_order(&self) {
        let Some(file) = self.order_file.lock().unwrap().clone() else {
            return;
        };
        let order = self.order.lock().unwrap();
        let _ = std::fs::write(file, json!(&*order).to_string());
    }

    /// Moves the band of the worktree `key` one place among its siblings, `step` the
    /// direction: at the top level with all that stands under it, a nested one only
    /// among the worktrees under the same parent. At either end nothing moves. The
    /// order is kept from then on (`board-order.json`); remora never reorders by itself.
    pub fn move_band(&self, key: &str, step: i32) -> bool {
        let known = self.board_keys();
        let order = tree(
            &known,
            &self.parents.lock().unwrap(),
            &self.choices.lock().unwrap(),
        );
        let Some(moved) = crate::board::band_moved(&order, key, step) else {
            return false;
        };
        let mut arranged = self.order.lock().unwrap();
        *arranged = merged(&arranged, moved);
        drop(arranged);
        self.save_order();
        self.regroup();
        self.wake();
        true
    }

    /// The group keys of the board in its order, "elsewhere" (the empty key) included.
    fn board_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for s in self.list() {
            let key = s.group().key;
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    /// The groups on the board, in the order they first appear.
    fn group_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for s in self.list() {
            let key = s.group().key;
            if !key.is_empty() && !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    /// Says that one worktree came from another, so it is shown under it, this run and
    /// the next.
    pub fn set_parent(&self, child: &Path, parent: &Path) {
        let (child, parent) = (group_key(child), group_key(parent));
        if child == parent {
            return;
        }
        let mut parents = self.parents.lock().unwrap();
        if parents.get(&child) == Some(&parent) {
            return;
        }
        parents.insert(child, parent);
        drop(parents);
        self.save_parents();
    }

    /// Sorts the terminals by the work they belong to and tells each its group: the
    /// worktree it is in, or failing that its folder. Worktrees keep the order in which
    /// they first appeared; one that came from another, or lies inside it, follows it.
    pub fn regroup(&self) {
        // A worktree an agent added stands under the worktree the agent works in.
        for session in self.list() {
            let spun_out = session.take_spun_out();
            let here = session.worktree().or_else(|| session.dir());
            for dir in spun_out {
                if let Some(here) = &here {
                    self.set_parent(&dir, here);
                }
            }
        }
        let mut list = self.sessions.lock().unwrap();
        let keys: Vec<String> = list
            .iter()
            .map(|s| {
                s.worktree()
                    .or_else(|| s.dir())
                    .map_or(String::new(), |d| group_key(&d))
            })
            .collect();
        let mut known: Vec<&String> = Vec::new();
        for key in &keys {
            if !known.contains(&key) {
                known.push(key);
            }
        }
        let mut known: Vec<String> = known.into_iter().cloned().collect();
        // The order the user gave the bands; the ones it does not name come after, in
        // the order they appeared, and one under a parent after its parent (`tree`).
        let arranged = self.order.lock().unwrap();
        if !arranged.is_empty() {
            known.sort_by_key(|k| arranged.iter().position(|a| a == k).unwrap_or(usize::MAX));
        }
        drop(arranged);
        let order = tree(
            &known,
            &self.parents.lock().unwrap(),
            &self.choices.lock().unwrap(),
        );
        let place = |key: &String| order.iter().position(|(k, _)| k == key).unwrap_or(0);
        for (session, key) in list.iter().zip(&keys) {
            let name = key.rsplit('/').next().unwrap_or("").to_string();
            session.set_group(Group {
                key: key.clone(),
                name: if key.is_empty() {
                    "elsewhere".into()
                } else {
                    name
                },
                branch: session.branch(),
                depth: order[place(key)].1,
            });
        }
        let mut sorted: Vec<(usize, Arc<Session>)> = list
            .iter()
            .zip(&keys)
            .map(|(s, k)| (place(k), s.clone()))
            .collect();
        sorted.sort_by_key(|(at, _)| *at);
        *list = sorted.into_iter().map(|(_, s)| s).collect();
    }

    /// Moves a terminal so many places along its worktree; the first one is the large
    /// tile on the board. Never past the worktree's ends, never a tile without a
    /// terminal. The order is what `saved` writes, so it is kept for the next start.
    pub fn move_session(&self, id: u32, step: i32) -> bool {
        let mut list = self.sessions.lock().unwrap();
        let Some(from) = list.iter().position(|s| s.id == id) else {
            return false;
        };
        let key = list[from].group().key;
        let ours = |s: &Arc<Session>| s.group().key == key && s.state() != State::Dormant;
        let run: Vec<usize> = (0..list.len()).filter(|i| ours(&list[*i])).collect();
        let at = run.iter().position(|i| *i == from);
        let to = at.and_then(|at| run.get((at as i32 + step).max(0) as usize).copied());
        match to.filter(|to| *to != from && ours(&list[from])) {
            Some(to) => {
                let session = list.remove(from);
                list.insert(to, session);
                true
            }
            None => false,
        }
    }

    pub fn list(&self) -> Vec<Arc<Session>> {
        self.sessions.lock().unwrap().clone()
    }

    /// Gives terminal `id` the key `number` (#185), taking it from whichever terminal had
    /// it; gives it back to nobody when `id` has it already. The one place a number is
    /// given while remora runs: the window and the browser view both come here, and the
    /// list stays locked throughout, so two terminals never have one number.
    pub fn give_number(&self, id: u32, number: u8) -> Result<Numbered, String> {
        if number > 9 {
            return Err("a number is 0 to 9".into());
        }
        let done = {
            let list = self.sessions.lock().unwrap();
            let target = list.iter().find(|s| s.id == id).ok_or("no such terminal")?;
            if target.dormant {
                return Err(crate::board::NO_NUMBER_HERE.into());
            }
            if target.number() == Some(number) {
                target.set_number(None);
                Numbered::Taken
            } else {
                let mut from = None;
                for other in list.iter().filter(|s| s.number() == Some(number)) {
                    other.set_number(None);
                    from = Some(other.id);
                }
                target.set_number(Some(number));
                Numbered::Given { from }
            }
        };
        self.wake();
        Ok(done)
    }

    /// Gives `number` to `session` if no terminal has it: for terminals started again
    /// from the saved list, whose file may have been damaged.
    fn give_number_if_free(&self, session: &Session, number: Option<u8>) {
        let Some(number) = number.filter(|n| *n <= 9) else {
            return;
        };
        let list = self.sessions.lock().unwrap();
        if !list.iter().any(|s| s.number() == Some(number)) {
            session.set_number(Some(number));
        }
    }

    pub fn get(&self, id: u32) -> Option<Arc<Session>> {
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }

    fn hook_file(&self, id: u32) -> Option<PathBuf> {
        Some(self.hook_dir.as_ref()?.join(format!("{id}.jsonl")))
    }

    /// Starts a program (the user's shell when `command` is empty) in a new session.
    /// `cwd` is the folder it starts in; without one, the folder remora runs in.
    pub fn spawn(&self, command: &[String], cwd: Option<&Path>) -> Result<Arc<Session>, String> {
        self.spawn_with_env(command, cwd, None)
    }

    /// The same, with one more variable set for the program.
    fn spawn_with_env(
        &self,
        command: &[String],
        cwd: Option<&Path>,
        extra: Option<(String, String)>,
    ) -> Result<Arc<Session>, String> {
        let kind = if command.is_empty() {
            Kind::Shell
        } else {
            Kind::Other
        };
        let fallback;
        let command = if command.is_empty() {
            fallback = default_command();
            &fallback
        } else {
            command
        };
        // Without a folder it starts where remora did; say so, so the tile knows its place.
        let cwd = cwd.or(self.home.as_deref());
        // A worktree being removed: no terminal starts there, not even a restart.
        // Held until the terminal is in the list, so a removal that claims the folder
        // meanwhile sees it.
        let gate = self.spawn_gate.read().unwrap();
        if let Some(why) = self.refusal() {
            return Err(why.into());
        }
        if cwd.is_some_and(|d| self.being_removed(d)) {
            return Err("this worktree is being removed".into());
        }
        let (cols, rows) = *self.grid.lock().unwrap();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let env: Vec<(String, String)> = self
            .hook_file(id)
            .map(|f| {
                (
                    hooks::HOOK_FILE_VAR.to_string(),
                    f.to_string_lossy().to_string(),
                )
            })
            .into_iter()
            .chain(extra)
            .collect();
        let s = Session::spawn(
            id,
            command,
            cols,
            rows,
            self.clock.clone(),
            self.wake.clone(),
            &env,
            cwd,
        )?;
        s.set_kind(kind);
        s.refresh();
        self.sessions.lock().unwrap().push(s.clone());
        self.ran.store(true, Ordering::Relaxed);
        drop(gate);
        self.regroup();
        Ok(s)
    }

    /// Whether a terminal was started in this run. It stays true when that terminal is
    /// closed before anyone looked: `serve` ends then, not waits for ever.
    pub fn ran(&self) -> bool {
        self.ran.load(Ordering::Relaxed)
    }

    /// Starts Claude Code in a new session, with remora's hooks switched on for just that
    /// run. Claude Code's own settings file is not touched.
    pub fn spawn_agent(&self, cwd: Option<&Path>) -> Result<Arc<Session>, String> {
        self.spawn_agent_with(cwd, None, None, None)
    }

    /// Starts Claude Code, picking up the conversation with this name when one is given.
    pub fn spawn_agent_resuming(
        &self,
        cwd: Option<&Path>,
        resume: Option<&str>,
        model: Option<&str>,
    ) -> Result<Arc<Session>, String> {
        self.spawn_agent_with(cwd, resume, None, model)
    }

    /// Starts Claude Code: picking up a conversation, or with a first prompt handed over
    /// as it starts. The prompt is an argument of the program, not typed into it.
    pub fn spawn_agent_with(
        &self,
        cwd: Option<&Path>,
        resume: Option<&str>,
        prompt: Option<&str>,
        model: Option<&str>,
    ) -> Result<Arc<Session>, String> {
        self.start_agent(cwd, resume, prompt, model, false)
    }

    /// The same; `restarted` when remora brings the conversation back after a restart,
    /// so that the hook can tell it.
    fn start_agent(
        &self,
        cwd: Option<&Path>,
        resume: Option<&str>,
        prompt: Option<&str>,
        model: Option<&str>,
        restarted: bool,
    ) -> Result<Arc<Session>, String> {
        if let Some(why) = self.refusal() {
            return Err(why.into());
        }
        let named = self.agent_program.lock().unwrap().clone();
        let mut command = named
            .unwrap_or_else(hooks::find_claude)
            .ok_or("claude was not found on the PATH")?;
        let dir = self.hook_dir.as_ref().ok_or("no folder for hook events")?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let settings = dir.join("claude-settings.json");
        let text = hooks::fragment(&exe.to_string_lossy()).to_string();
        std::fs::write(&settings, text).map_err(|e| format!("{}: {e}", settings.display()))?;
        command.push("--settings".into());
        command.push(settings.to_string_lossy().to_string());
        if let Some(model) = model {
            command.push("--model".into());
            command.push(model.to_string());
        }
        if let Some(id) = resume {
            command.push("--resume".into());
            command.push(id.to_string());
        }
        if let Some(prompt) = prompt {
            command.push(prompt.to_string());
        }
        let told = resume
            .filter(|_| restarted)
            .map(|id| (hooks::RESTARTED_VAR.to_string(), id.to_string()));
        let session = self.spawn_with_env(&command, cwd, told)?;
        session.set_kind(Kind::Agent);
        Ok(session)
    }

    /// A tile for a worktree with no terminal in it.
    pub fn add_dormant(&self, dir: &Path, shown_branch: Option<&str>) -> Arc<Session> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let s = Session::dormant(id, dir, shown_branch, self.clock.clone());
        s.set_kept(self.kept.lock().unwrap().remove(&group_key(dir)));
        self.sessions.lock().unwrap().push(s.clone());
        self.regroup();
        s
    }

    /// Starts a terminal in the worktree of a dormant tile (Claude Code when `agent`)
    /// and puts it in the tile's place.
    pub fn wake_dormant(&self, id: u32, agent: bool) -> Result<Arc<Session>, String> {
        self.wake_dormant_with(id, agent, None, None)
    }

    /// The same, for an agent with a first prompt and a model (None: Claude Code's own).
    pub fn wake_dormant_with(
        &self,
        id: u32,
        agent: bool,
        prompt: Option<&str>,
        model: Option<&str>,
    ) -> Result<Arc<Session>, String> {
        // A tile the user closed is not woken, even before it is reaped.
        let tile = self
            .get(id)
            .filter(|s| s.dormant && !s.dismissed())
            .ok_or("not a dormant tile")?;
        let dir = tile.start_dir.clone();
        if dir
            .as_ref()
            .is_some_and(|d| self.making.lock().unwrap().contains(d))
        {
            return Err("no worktree here yet: see its tile".into());
        }
        let session = if agent {
            self.spawn_agent_with(dir.as_deref(), None, prompt, model)?
        } else {
            self.spawn(&[], dir.as_deref())?
        };
        session.set_pr(tile.pr());
        let mut list = self.sessions.lock().unwrap();
        list.retain(|s| s.id != session.id);
        match list.iter().position(|s| s.id == id) {
            Some(i) => list[i] = session.clone(),
            None => list.push(session.clone()),
        }
        drop(list);
        self.regroup();
        Ok(session)
    }

    /// Closes a session. A dormant tile leaves the board: for good when it was one of
    /// remora's own worktrees (find brings it back), else for this run. So does the
    /// worktree of the last terminal on the board there, unless it holds work that is
    /// nowhere else (`settle_leaving`); where remora started and the main worktree stay.
    /// No worktree is touched.
    pub fn close(&self, session: &Session) {
        if let (true, Some(dir)) = (session.dormant, &session.start_dir) {
            self.take_off(dir);
            self.making.lock().unwrap().retain(|d| d != dir);
            self.unmade.lock().unwrap().retain(|d| d != dir);
        }
        if !session.dormant {
            self.last_one_leaves(session);
        }
        // The user closed it: forget it at once, not only after it has been gone a while.
        if let Some(file) = self.save_file.lock().unwrap().as_ref() {
            let _ = std::fs::write(file, self.saved_without(session.id, Duration::ZERO));
        }
        session.kill();
    }

    /// Takes a worktree off the board: for good when it was one of remora's own (find
    /// brings it back), else for this run.
    fn take_off(&self, dir: &Path) {
        self.hidden.lock().unwrap().push(dir.to_path_buf());
        let key = group_key(dir);
        let mut own = self.own.lock().unwrap();
        if own.contains(&key) {
            own.retain(|k| *k != key);
            drop(own);
            self.save_own();
        }
        // A worktree with a parent counts as own again at the next start (load_own).
        if self.parents.lock().unwrap().remove(&key).is_some() {
            self.save_parents();
        }
        // Forgotten: brought back, it enters as a new worktree does.
        let mut order = self.order.lock().unwrap();
        if order.contains(&key) {
            order.retain(|k| *k != key);
            drop(order);
            self.save_order();
        }
    }

    /// When `session` is the last terminal on the board in its worktree, the worktree
    /// leaves at once and waits for its git check, which may bring it back as a tile
    /// that says why. Where remora started and the main worktree always keep theirs.
    fn last_one_leaves(&self, session: &Session) {
        let Some(dir) = session.worktree() else {
            return;
        };
        let here = |s: &Session| s.worktree().is_some_and(|w| git::same_dir(&w, &dir));
        let others = self
            .list()
            .into_iter()
            .any(|s| s.id != session.id && !s.dormant && !s.dismissed() && here(&s));
        let home = self.home.as_deref().and_then(git::worktree_of);
        let main = git::worktrees(&dir).into_iter().next();
        let always = home
            .iter()
            .chain(main.iter())
            .any(|d| git::same_dir(d, &dir));
        if others || always {
            return;
        }
        let merged = session.pr().is_some_and(|p| p.state == "merged");
        self.hidden.lock().unwrap().push(dir.clone());
        self.leaving.lock().unwrap().push((dir, merged));
    }

    /// Runs the git check of each worktree whose last terminal was closed: one that
    /// holds nothing that is nowhere else leaves the board (find brings it back); one
    /// that does comes back as a tile that says what (`git::unfinished`). Returns true
    /// when one came back.
    pub fn settle_leaving(&self) -> bool {
        let leaving = std::mem::take(&mut *self.leaving.lock().unwrap());
        let mut back = false;
        for (dir, merged) in leaving {
            match git::unfinished(&dir, merged) {
                Some(why) => {
                    self.kept.lock().unwrap().insert(group_key(&dir), why);
                    self.hidden
                        .lock()
                        .unwrap()
                        .retain(|d| !git::same_dir(d, &dir));
                    back = true;
                }
                None => self.take_off(&dir),
            }
        }
        back
    }

    pub fn add_scripted(&self, name: &str, cols: u16, rows: u16) -> Arc<Session> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let s = Session::scripted(id, name, cols, rows, self.clock.clone());
        self.sessions.lock().unwrap().push(s.clone());
        self.regroup();
        s
    }

    /// Drops sessions that have ended and have nothing left to show. Returns how many went.
    pub fn reap(&self) -> usize {
        let mut list = self.sessions.lock().unwrap();
        let before = list.len();
        let mut reaped = self.reaped.lock().unwrap();
        reaped.retain(|(_, at, _)| at.elapsed() <= RECENTLY_ENDED);
        let mut kept = 0;
        list.retain(|s| {
            if !s.gone() {
                kept += 1;
                return true;
            }
            if let (Some(saved), Some(at)) = (s.saved_counting(RECENTLY_ENDED), s.ended_at()) {
                reaped.push((kept, at, saved));
            }
            false
        });
        before - list.len()
    }

    /// Sets the grid new sessions start with, and gives each session in the list its own:
    /// narrower for terminals side by side. `grids` goes with `list`, in its order.
    pub fn resize_each(&self, full: (u16, u16), list: &[Arc<Session>], grids: &[(u16, u16)]) {
        *self.grid.lock().unwrap() = full;
        for (s, (cols, rows)) in list.iter().zip(grids) {
            s.resize(*cols, *rows);
        }
    }

    /// The grid every pty session gets: what fits the window when a session is in focus.
    pub fn resize_all(&self, cols: u16, rows: u16) {
        *self.grid.lock().unwrap() = (cols, rows);
        for s in self.list() {
            s.resize(cols, rows);
        }
    }

    /// Removes the hook files. Call when the app ends; a hub that other threads still
    /// hold is never dropped.
    /// Names the program to start as Claude Code instead of looking for it; `None` acts
    /// as if there were none.
    pub fn set_agent_program(&self, program: Option<Vec<String>>) {
        *self.agent_program.lock().unwrap() = Some(program);
    }

    /// What to start again next time, as text for the state folder.
    pub fn saved(&self) -> String {
        self.saved_without(0, Duration::ZERO)
    }

    /// As `saved`, and what ended within `recent` counts as still running, unless the
    /// user closed it: for a quit asked for from outside, which at a shutdown or logout
    /// often comes after the programs were asked to end (#180).
    pub fn saved_counting(&self, recent: Duration) -> String {
        self.saved_without(0, recent)
    }

    fn saved_without(&self, id: u32, recent: Duration) -> String {
        let sessions: Vec<Arc<Session>> = self.list().into_iter().filter(|s| s.id != id).collect();
        // A conversation that ended in one terminal and runs in another now was moved
        // there: it comes back once, where it runs (#180).
        let running: Vec<(u32, String)> = sessions
            .iter()
            .filter_map(|s| Some((s.id, s.running_conversation()?)))
            .collect();
        let elsewhere = |id: u32, conversation: &str| {
            running
                .iter()
                .any(|(other, c)| *other != id && c == conversation)
        };
        // A conversation comes back once (#180, #189): where a program runs it, else where
        // a program ended with it last; one that only ran here before gives way to both.
        let first: Vec<Option<Saved>> = sessions.iter().map(|s| s.saved_counting(recent)).collect();
        let claims: Vec<Option<(u8, Option<Instant>)>> = sessions
            .iter()
            .zip(&first)
            .map(|(s, saved)| s.claim_on(saved.as_ref()?.resume.as_deref()?))
            .collect();
        let mut list: Vec<Option<Saved>> = first
            .iter()
            .enumerate()
            .map(|(i, saved)| {
                let saved = saved.clone()?;
                let Some(c) = saved.resume.as_deref() else {
                    return Some(saved);
                };
                let beaten = (0..sessions.len()).any(|j| {
                    j != i
                        && first[j].as_ref().and_then(|o| o.resume.as_deref()) == Some(c)
                        && claims[j] > claims[i]
                });
                match beaten {
                    true => sessions[i].saved_counting_without_conversation(recent),
                    false => Some(saved),
                }
            })
            .collect();
        if !recent.is_zero() {
            // A number is one terminal's (#185): one in the list keeps it over one that
            // ended, and of two that ended, the one that ended later.
            let live: Vec<u8> = list.iter().flatten().filter_map(|s| s.number).collect();
            let reaped: Vec<(usize, Instant, Saved)> = self
                .reaped
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, when, _)| when.elapsed() <= recent)
                .cloned()
                .collect();
            for (i, (at, when, saved)) in reaped.iter().enumerate() {
                let mut saved = saved.clone();
                if saved.resume.as_deref().is_some_and(|c| elsewhere(0, c)) {
                    saved.resume = None;
                    saved.agent = false;
                }
                let later = |(j, (_, other, s)): (usize, &(usize, Instant, Saved))| {
                    s.number == saved.number && (*other, j) > (*when, i)
                };
                if saved.number.is_some_and(|n| live.contains(&n))
                    || reaped.iter().enumerate().any(later)
                {
                    saved.number = None;
                }
                list.insert((*at).min(list.len()), Some(saved));
            }
        }
        let list: Vec<Value> = list
            .into_iter()
            .flatten()
            .map(|s| {
                let mut entry = json!({ "dir": s.dir, "agent": s.agent, "resume": s.resume,
                        "turn_open": s.turn_open, "model": s.model });
                // Left out without one: an older remora reads the file as it always did.
                if let Some(number) = s.number {
                    entry["number"] = json!(number);
                }
                entry
            })
            .collect();
        json!({ "sessions": list }).to_string()
    }

    /// Starts again what `saved` wrote down: a shell or Claude Code in each folder, the
    /// agents with their conversations. Skips folders that are gone. Returns how many
    /// terminals it started.
    pub fn restore(&self, text: &str) -> usize {
        // Tests run side by side and share conversation ids: they never look at the
        // machine's processes here (`restore_with` is tested with its own holder).
        if cfg!(test) {
            return self.restore_with(text, |_| None);
        }
        self.restore_with(text, |id| {
            // A Claude Code of the remora that just ended may still be on its way out.
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                let holder = hooks::conversation_holder(id);
                if holder.is_none() || std::time::Instant::now() >= deadline {
                    return holder;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        })
    }

    /// The same, with `holder` saying which process already runs a conversation: that
    /// one is never started a second time (#103). Its folder gets a shell that says so,
    /// and stays in the saved list, so the next start looks again.
    pub fn restore_with(&self, text: &str, holder: impl Fn(&str) -> Option<u32>) -> usize {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return 0;
        };
        let mut started = 0;
        for item in value["sessions"].as_array().into_iter().flatten() {
            // Checked before narrowing: 259 is no number, not 3. One a terminal started
            // before has (a damaged file) is not given a second time.
            let number = item["number"].as_u64().filter(|n| *n <= 9).map(|n| n as u8);
            let Some(dir) = item["dir"]
                .as_str()
                .map(PathBuf::from)
                .filter(|d| d.is_dir())
            else {
                continue;
            };
            let agent = item["agent"].as_bool() == Some(true);
            let outside = agent
                .then(|| item["resume"].as_str().and_then(&holder))
                .flatten();
            let resumed = (agent && outside.is_none())
                .then(|| {
                    let model = item["model"].as_str();
                    self.start_agent(Some(&dir), item["resume"].as_str(), None, model, true)
                        .ok()
                })
                .flatten();
            // Without Claude Code on this machine the folder at least gets its shell back.
            let resume = item["resume"].as_str();
            if let Some(agent) = resumed {
                if item["turn_open"].as_bool() == Some(true) {
                    agent.mark_interrupted();
                }
                self.give_number_if_free(&agent, number);
                started += 1;
            } else if let Ok(shell) = self.spawn(&[], Some(&dir)) {
                if agent {
                    shell.remember_agent(resume);
                }
                shell.set_outside(outside);
                self.give_number_if_free(&shell, number);
                started += 1;
            }
        }
        started
    }

    /// Keeps the file up to date with what runs, until the hub is gone or `freeze` is
    /// called. A change is written once it has lasted a few seconds: when the machine
    /// shuts down, terminals die moments before remora does, and that must not count as
    /// the user closing them.
    pub fn persist(self: &Arc<Hub>, file: PathBuf) {
        *self.save_file.lock().unwrap() = Some(file.clone());
        let hub = Arc::downgrade(self);
        std::thread::spawn(move || {
            let mut written = std::fs::read_to_string(&file).unwrap_or_default();
            let mut seen = (String::new(), 0u32);
            let mut tick = 0u32;
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let Some(hub) = hub.upgrade() else {
                    return;
                };
                if hub.frozen.load(Ordering::Relaxed) {
                    return;
                }
                tick += 1;
                if tick.is_multiple_of(5) {
                    hub.find_agents();
                    hub.read_costs();
                }
                let now = hub.saved();
                seen = if now == seen.0 {
                    (now, seen.1 + 1)
                } else {
                    (now, 0)
                };
                if seen.0 != written && seen.1 >= 4 {
                    // Whole or not at all: write beside it, then swap.
                    let temp = file.with_extension("json.new");
                    if std::fs::write(&temp, &seen.0).is_ok()
                        && std::fs::rename(&temp, &file).is_ok()
                    {
                        written = seen.0.clone();
                    }
                }
            }
        });
    }

    /// Stops `persist`: what follows is remora closing, not the user closing terminals.
    /// The agents in the middle of a turn: what quitting now would cut off.
    pub fn in_turn(&self) -> Vec<Arc<Session>> {
        self.list().into_iter().filter(|s| s.in_turn()).collect()
    }

    /// The agents a restart when idle waits for: in a turn, or with work in the
    /// background.
    pub fn holding(&self) -> Vec<Arc<Session>> {
        let mut all = self.list();
        all.retain(|s| s.holds_restart());
        all
    }

    /// How many agents a restart when idle waits for.
    pub fn busy(&self) -> usize {
        self.holding().len()
    }

    /// The header's note about remora itself, the same in the window, a browser view and
    /// `ctl list`: the countdown before a restart, else where an update stands. An update
    /// that waits says so when no agent is in a turn and background work alone holds it.
    pub fn header_note(&self) -> Option<String> {
        // A restart never cuts git off while it removes a worktree: it waits, and says so.
        // Quitting is not held up; git then finishes on its own.
        if self.restart.lock().unwrap().is_some() {
            if let Some((dir, so_far)) = self.worktree_starting() {
                let dir = git::shown(&dir.to_string_lossy());
                return Some(format!(
                    "restart waits for the worktree {dir} to be made ({} s so far, at most {} s)",
                    so_far / 1000,
                    RESTART_MAKE_WAIT_MS / 1000
                ));
            }
            if let Some(dir) = self.removal_running() {
                let since = self
                    .removing_since
                    .lock()
                    .unwrap()
                    .unwrap_or(self.clock.now());
                let secs = self.clock.now().saturating_sub(since) / 1000;
                let dir = git::shown(&dir.to_string_lossy());
                return Some(format!(
                    "restart waits for git to remove {dir} ({secs} s so far)"
                ));
            }
        }
        if let Some(warning) = self.restart_note() {
            return Some(warning);
        }
        if let Some(note) = self.handover_note.lock().unwrap().clone() {
            return Some(note);
        }
        let note = match self.update() {
            Update::Waiting(commit) if self.in_turn().is_empty() => {
                Some(waiting_note(&commit, self.busy()))
            }
            update => update.note(),
        };
        // The window's user sees no error output: a shut outside door shows here.
        note.or_else(|| {
            (*self.outside_off.lock().unwrap())
                .then(|| "outside address off: remora outside says why".to_string())
        })
    }

    /// Whether the outside address is set but its door shut (`server.rs`).
    pub fn set_outside_off(&self, off: bool) {
        *self.outside_off.lock().unwrap() = off;
        self.wake();
    }

    pub fn update(&self) -> Update {
        self.update.lock().unwrap().clone()
    }

    pub fn set_update(&self, update: Update) {
        *self.update.lock().unwrap() = update;
        self.wake();
    }

    /// Looks for new commits upstream of the checkout this remora was built from: now,
    /// and then every ten minutes. Each look is one `git fetch`.
    pub fn watch_updates(self: &Arc<Hub>) {
        let build = crate::update::Build::this();
        let Some(source) = build.source.clone() else {
            return;
        };
        self.set_update_source(&source);
        let hub = Arc::downgrade(self);
        std::thread::spawn(move || loop {
            let found = crate::update::behind(&source, &build.commit);
            let Some(hub) = hub.upgrade() else {
                return;
            };
            let auto = crate::update::auto_update_on();
            let builder: crate::update::SharedBuilder = Arc::new(crate::update::cargo_build);
            hub.look_for_update(found.ok(), auto, &build.branch, builder);
            drop(hub);
            std::thread::sleep(Duration::from_secs(600));
        });
    }

    /// What one look found: `behind` commits upstream (None: could not tell). With
    /// auto update on, new commits are pulled and built at once, and remora restarts
    /// into them once no agent is in a turn; unless the checkout is not on the branch it
    /// was built from, or holds changes. Off, the header only counts them.
    pub fn look_for_update(
        self: &Arc<Hub>,
        behind: Option<usize>,
        auto: bool,
        built_branch: &str,
        builder: crate::update::SharedBuilder,
    ) {
        let now = self.update();
        // An update that runs, is ready, waits or failed says more than a count.
        if !matches!(now, Update::None | Update::Behind(_) | Update::Paused(_)) {
            return;
        }
        let count = behind.unwrap_or(0);
        if !auto || count == 0 {
            self.set_update(behind.map(Update::Behind).unwrap_or(Update::None));
            return;
        }
        let source = self.update_source.lock().unwrap().clone();
        let blocked = match &source {
            Some(source) => crate::update::auto_blocker(source, built_branch),
            None => Some("this remora was not built from a git checkout".into()),
        };
        match blocked {
            Some(why) => self.set_update(Update::Paused(why)),
            None => {
                let _ = self.start_update_with(builder, true);
            }
        }
    }

    /// Names the checkout an update pulls and builds.
    pub fn set_update_source(&self, source: &Path) {
        *self.update_source.lock().unwrap() = Some(source.to_path_buf());
    }

    /// Pulls and builds this remora's checkout in the background; the header follows
    /// along. Returns at once. Refuses while one runs, or without a checkout.
    pub fn start_update(self: &Arc<Hub>) -> Result<(), String> {
        self.start_update_with(Arc::new(crate::update::cargo_build), false)
    }

    /// The same with a builder of one's own; `then_restart` asks for a restart once no
    /// agent is in a turn, after a build that worked (auto update). A failed one changes
    /// nothing that runs.
    pub fn start_update_with(
        self: &Arc<Hub>,
        builder: crate::update::SharedBuilder,
        then_restart: bool,
    ) -> Result<(), String> {
        let Some(source) = self.update_source.lock().unwrap().clone() else {
            return Err("this remora was not built from a git checkout".into());
        };
        {
            let mut update = self.update.lock().unwrap();
            if matches!(*update, Update::Running(_)) {
                return Err("an update is running already".into());
            }
            *update = Update::Running("starting".into());
        }
        self.wake();
        let hub = Arc::downgrade(self);
        std::thread::spawn(move || {
            let say = |doing: &str| {
                if let Some(hub) = hub.upgrade() {
                    hub.set_update(Update::Running(doing.to_string()));
                }
            };
            let mut say = say;
            let result = crate::update::update(&source, &*builder, &mut say);
            if let Some(hub) = hub.upgrade() {
                match result {
                    Ok(commit) => {
                        let short = commit[..commit.len().min(7)].to_string();
                        if then_restart {
                            hub.set_update(Update::Waiting(short));
                            hub.request_restart(true);
                        } else {
                            hub.set_update(Update::Ready(short));
                        }
                    }
                    Err(why) => hub.set_update(Update::Failed(why)),
                }
            }
        });
        Ok(())
    }

    /// Asks remora to restart: at once, or once no agent is in a turn.
    pub fn request_restart(&self, when_idle: bool) {
        *self.restart.lock().unwrap() = Some(when_idle);
        *self.handover_note.lock().unwrap() = None;
        self.wake();
    }

    /// True once a restart was asked for and may happen now. One that waits for idle
    /// needs every turn and all background work of agents ended, no line of remora's
    /// open, `RESTART_CALM_MS` without a key in remora, and then `RESTART_WARN_MS` of
    /// warning in the header with none either.
    pub fn restart_due(&self) -> bool {
        let wanted = *self.restart.lock().unwrap();
        // Never while git removes a worktree: that waits, whatever was asked. Nor while a
        // worktree is made and its terminal not yet started, for a while (#179).
        if wanted.is_some()
            && (self.removal_running().is_some() || self.worktree_starting().is_some())
        {
            return false;
        }
        match wanted {
            Some(false) => return true,
            None => return false,
            Some(true) => {}
        }
        let now = self.clock.now();
        let (last, open) = {
            let activity = self.activity.lock().unwrap();
            (activity.0, !activity.1.is_empty())
        };
        let calm = last.is_none_or(|at| now.saturating_sub(at) >= RESTART_CALM_MS);
        let mut countdown = self.countdown.lock().unwrap();
        if open || !calm || self.busy() > 0 {
            *countdown = None;
            return false;
        }
        match *countdown {
            None => {
                *countdown = Some(now);
                drop(countdown);
                self.wake();
                false
            }
            Some(from) => now.saturating_sub(from) >= RESTART_WARN_MS,
        }
    }

    /// Decides the restart once it is due (`restart_due`), and from then on no terminal
    /// starts, wherever it is asked for: what is starting now is in the list when this
    /// returns, so the list saved after it is whole (#174). True once decided; a restart
    /// that waits (for idle, for a removal) is not decided until it is due.
    pub fn decide_restart(&self) -> bool {
        if self.restarting() {
            return true;
        }
        if !self.restart_due() {
            return false;
        }
        let _gate = self.spawn_gate.write().unwrap();
        // A worktree asked for since `restart_due` looked: the restart waits for it.
        if self.worktree_starting().is_some() {
            return false;
        }
        // Written now, while everything still runs: if it cannot be, the restart is taken
        // back and remora goes on, rather than end terminals that would not come back.
        // An update's restart and one when idle come here too (#186).
        if let Err(why) = self.write_list_for_restart() {
            *self.restart.lock().unwrap() = None;
            let note = format!("restart taken back: {why}");
            eprintln!("remora: {note}");
            *self.handover_note.lock().unwrap() = Some(note);
            self.wake();
            return false;
        }
        self.restarting.store(true, Ordering::SeqCst);
        true
    }

    /// Where a run without a saved list hands its terminals over at a restart (#186).
    pub fn hand_over_to(&self, file: PathBuf) {
        *self.handover_file.lock().unwrap() = Some(file);
    }

    /// Whether this run hands its terminals over at a restart, rather than leave them in
    /// its saved list: the next remora then picks them up and goes on as a fresh run.
    pub fn hands_over(&self) -> bool {
        self.save_file.lock().unwrap().is_none() && self.handover_file.lock().unwrap().is_some()
    }

    /// What a start says when it found nothing to pick up (#186): in the header.
    pub fn set_handover_note(&self, note: String) {
        *self.handover_note.lock().unwrap() = Some(note);
        self.wake();
    }

    /// Writes what runs now where the next remora finds it after a restart: the saved
    /// list, or the handover of a run without one. Nothing to write is fine (a scenario).
    /// A temp name of its own: `persist` may be writing beside the list at this moment.
    pub fn write_list_for_restart(&self) -> Result<(), String> {
        self.write_list(true, Duration::ZERO)
    }

    fn write_list(&self, restart: bool, recent: Duration) -> Result<(), String> {
        let saved = self.save_file.lock().unwrap().clone();
        let file = match saved {
            Some(file) => file,
            None if restart => match self.handover_file.lock().unwrap().clone() {
                Some(file) => file,
                None => return Ok(()),
            },
            None => return Ok(()),
        };
        let temp = file.with_extension("json.restart");
        std::fs::write(&temp, self.saved_counting(recent))
            .and_then(|()| std::fs::rename(&temp, &file))
            .map_err(|e| {
                let _ = std::fs::remove_file(&temp);
                format!("cannot write {}: {e}", file.display())
            })
    }

    /// A worktree a restart waits for: made by `start_worktree`, its terminal not yet in
    /// the list, asked for less than `RESTART_MAKE_WAIT_MS` ago. With how long so far (ms).
    pub fn worktree_starting(&self) -> Option<(PathBuf, u64)> {
        let now = self.clock.now();
        self.starting
            .lock()
            .unwrap()
            .iter()
            .map(|(dir, since)| (dir.clone(), now.saturating_sub(*since)))
            .filter(|(_, so_far)| *so_far < RESTART_MAKE_WAIT_MS)
            .max_by_key(|(_, so_far)| *so_far)
    }

    /// Whether a restart is decided: remora is going, and starts no terminal.
    pub fn restarting(&self) -> bool {
        self.restarting.load(Ordering::SeqCst)
    }

    /// Decides to quit, as a restart is decided (#180): what is starting now is in the list
    /// when this returns, and from then on no terminal starts. It waits for nothing else:
    /// not for a worktree being made, nor for agents (the window asked before), nor for git
    /// removing a worktree, which then finishes on its own.
    pub fn decide_quit(&self) {
        let _gate = self.spawn_gate.write().unwrap();
        self.quitting.store(true, Ordering::SeqCst);
    }

    /// Why no terminal starts now: remora restarts or quits. None while it may.
    fn refusal(&self) -> Option<&'static str> {
        if self.restarting() {
            return Some(RESTARTING);
        }
        self.quitting.load(Ordering::SeqCst).then_some(QUITTING)
    }

    /// A key or click in remora (the window or a browser view): a restart when idle
    /// waits for calm again, and a warning that runs stops.
    pub fn note_input(&self) {
        self.activity.lock().unwrap().0 = Some(self.clock.now());
        *self.countdown.lock().unwrap() = None;
        *self.handover_note.lock().unwrap() = None;
    }

    /// Whether one of remora's own lines is open in the window (`who` 0) or a browser view
    /// (its viewer number): a restart when idle waits until none is.
    pub fn set_line_open(&self, who: u32, open: bool) {
        let mut activity = self.activity.lock().unwrap();
        match open {
            true => activity.1.insert(who),
            false => activity.1.remove(&who),
        };
        drop(activity);
        if open {
            *self.countdown.lock().unwrap() = None;
        }
    }

    /// The warning as if it began at `from`, with no restart asked for: for scenarios,
    /// which show it but never restart anything.
    pub fn show_countdown(&self, from: u64) {
        *self.countdown.lock().unwrap() = Some(from);
    }

    /// The header's warning while a restart when idle counts down.
    pub fn restart_note(&self) -> Option<String> {
        let from = (*self.countdown.lock().unwrap())?;
        let left = RESTART_WARN_MS.saturating_sub(self.clock.now().saturating_sub(from));
        let secs = left.div_ceil(1000).max(1);
        Some(match self.update() {
            Update::Waiting(commit) => {
                format!("restarting for {commit} in {secs} s: any key waits")
            }
            _ => format!("restarting in {secs} s: any key waits"),
        })
    }

    /// Whether a restart waits for agents to finish their turns.
    pub fn restart_waiting(&self) -> bool {
        *self.restart.lock().unwrap() == Some(true)
    }

    /// Looks below each terminal for a Claude Code started by hand, so a restart brings
    /// its conversation back even where no hooks report (`hooks::conversation_below`).
    pub fn find_agents(&self) {
        if let Some(dir) = hooks::claude_dir() {
            self.find_agents_in(&dir.join("sessions"));
        }
        // A conversation that ran outside remora and has ended: the note goes.
        let outside: Vec<_> = self
            .list()
            .into_iter()
            .filter(|s| s.outside().is_some())
            .collect();
        if !outside.is_empty() {
            let alive: Vec<u32> = hooks::processes().iter().map(|(pid, _)| *pid).collect();
            for s in outside {
                if s.outside().is_some_and(|pid| !alive.contains(&pid)) {
                    s.set_outside(None);
                }
            }
        }
    }

    /// Reads what each agent's conversation cost so far from its transcript, when the
    /// user turned costs on (`remora costs on`); off, no transcript is read and none shows.
    pub fn read_costs(&self) {
        if !crate::update::costs_on() {
            for s in self.list() {
                s.clear_cost();
            }
            return;
        }
        let Some(projects) = hooks::claude_dir().map(|d| d.join("projects")) else {
            return;
        };
        for s in self.list() {
            if let Some(id) = s.conversation() {
                s.set_cost(crate::cost::session_cost(&projects, &id));
            }
        }
    }

    fn find_agents_in(&self, sessions: &Path) {
        let list = self.list();
        if !sessions.is_dir() || list.iter().all(|s| s.pid().is_none()) {
            return;
        }
        let procs = hooks::processes();
        for s in list {
            if let Some(pid) = s.pid() {
                let found = hooks::claude_below(pid, &procs, sessions);
                let model = found
                    .as_ref()
                    .and_then(|(claude, _)| hooks::model_in(&hooks::args_of(*claude)));
                s.set_found_agent(found.map(|(_, id)| id), model);
            }
        }
    }

    /// Stops `persist` as remora ends, and writes the list down as the ending needs:
    /// before the programs are ended, so that they come back (#180).
    pub fn save_at_end(&self, ending: Ending) {
        match ending {
            Ending::Restart => self.freeze_and_save(true, Duration::ZERO),
            // A program that just ended was likely asked to end with remora.
            Ending::Asked => self.freeze_and_save(false, RECENTLY_ENDED),
            // Every program had ended. What ended by itself is still on the board and
            // so in the list; what the user closed or ended is not (#189). Written now,
            // or a terminal closed just before would come back.
            Ending::ByItself => self.freeze_and_save(false, Duration::ZERO),
        }
    }

    /// Stops writing the saved list as terminals end, and writes it down as it is now:
    /// for a restart, which must find every terminal that runs at this moment, in the
    /// handover of a run without a list. `recent` as for `saved_counting`. If it cannot be
    /// written, what the restart's decision wrote stands (#186).
    fn freeze_and_save(&self, restart: bool, recent: Duration) {
        self.find_agents();
        self.freeze();
        if let Err(why) = self.write_list(restart, recent) {
            eprintln!("remora: {why}");
        }
    }

    /// Ends every program of this remora, once its list is saved for a restart or for
    /// quitting: the next remora starts them again from that list (#174, #180). First as
    /// closing its terminal does, all at once, so that each can save; once all have ended,
    /// or after `wait`, what still runs is ended at once, with all it started. `wait` is
    /// asked again as it goes: a console closing meanwhile leaves less time. After the
    /// hard end it waits up to `settle` for the system to say they ended. `tell` hears
    /// how long it waits for how many programs, when there are any. Says how many it
    /// ended at once.
    pub fn end_terminals(
        &self,
        wait: impl Fn() -> Duration,
        settle: impl Fn() -> Duration,
        tell: impl FnOnce(usize, Duration),
    ) -> usize {
        let live: Vec<Arc<Session>> = self
            .list()
            .into_iter()
            .filter(|s| s.pid().is_some() && !s.program_ended())
            .collect();
        if !live.is_empty() {
            tell(live.len(), wait());
        }
        for s in &live {
            let s = s.clone();
            std::thread::spawn(move || s.hang_up());
        }
        let start = std::time::Instant::now();
        // By the programs, not their terminals: a closed console ends its output at once.
        while start.elapsed() < wait() && live.iter().any(|s| !s.program_ended()) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let left: Vec<&Arc<Session>> = live.iter().filter(|s| !s.program_ended()).collect();
        if !left.is_empty() {
            let procs = hooks::processes_born();
            for s in &left {
                s.end_tree(&procs);
            }
            // Ended now, but the system takes a moment to say so.
            let ended = Instant::now();
            while ended.elapsed() < settle() && left.iter().any(|s| !s.program_ended()) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        left.len()
    }

    pub fn freeze(&self) {
        self.frozen.store(true, Ordering::Relaxed);
    }

    pub fn cleanup(&self) {
        if let Some(dir) = &self.hook_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A number for one more viewer of sessions (a browser view).
    pub fn new_viewer(&self) -> u32 {
        self.open_viewers.fetch_add(1, Ordering::Relaxed);
        self.next_viewer.fetch_add(1, Ordering::Relaxed)
    }

    /// Takes a viewer away from every session, when its view closes.
    pub fn drop_viewer(&self, viewer: u32) {
        self.open_viewers.fetch_sub(1, Ordering::Relaxed);
        for s in self.list() {
            s.set_watched(viewer, false);
        }
    }

    pub fn set_has_window(&self) {
        self.has_window.store(true, Ordering::Relaxed);
    }

    /// What the team programs say, for the screen.
    pub fn team_view(&self) -> crate::board::TeamView {
        if let Some(shown) = self.team_shown.lock().unwrap().clone() {
            return shown;
        }
        self.team.lock().unwrap().view()
    }

    /// Shows this in place of what programs say: for scenarios.
    pub fn show_team(&self, view: crate::board::TeamView) {
        *self.team_shown.lock().unwrap() = Some(view);
        self.wake();
    }

    /// The user looks at the worktree with this group key: what changed there is seen.
    pub fn team_look(&self, key: &str) {
        // Called on every wake of the window: spread only when something was new.
        if self.team.lock().unwrap().look(&|w| w == key) {
            self.spread_reviews();
        }
    }

    /// Gives each terminal what a team program says of its pull request's review. Only
    /// while the programs are asked, so a scenario's own review states stay.
    fn spread_reviews(&self) {
        if !self.team_asked.load(Ordering::Relaxed) {
            return;
        }
        let keyed: Vec<(Arc<Session>, String, Option<u64>)> = self
            .list()
            .into_iter()
            .filter_map(|s| {
                let pr = s.pr().map(|p| p.number);
                s.worktree().map(|d| (s.clone(), group_key(&d), pr))
            })
            .collect();
        let reviews: Vec<_> = {
            let team = self.team.lock().unwrap();
            keyed
                .iter()
                .map(|(_, key, pr)| team.review(key, *pr))
                .collect()
        };
        let mut changed = false;
        for ((s, _, _), review) in keyed.iter().zip(reviews) {
            changed |= s.set_review(review);
        }
        if changed {
            self.wake();
        }
    }

    /// `remora login ID`: the team program's login, in a new terminal in the user's home
    /// folder that belongs to no worktree and closes when the program ends. Only ever
    /// started by the user.
    pub fn team_login(&self, login: &str) -> Result<Arc<Session>, String> {
        let (_, command) = self.team.lock().unwrap().login_command(login)?;
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .filter(|d| d.is_dir());
        let session = self.spawn(&command, home.as_deref())?;
        session.close_when_ended();
        self.logins.lock().unwrap().push(session.clone());
        Ok(session)
    }

    /// Asks the team programs, until the hub is gone: `team-programs.json` in `dir` names
    /// them, read again when it changes. Each call runs on a thread of its own, one of
    /// each kind per program at a time, so a slow program never slows the board.
    fn watch_team(self: &Arc<Hub>, dir: PathBuf) {
        use crate::team::{self, Reply};
        *self.team.lock().unwrap() = team::Team::new(team::Seen::load(dir.join("team-seen.json")));
        self.team_asked.store(true, Ordering::Relaxed);
        let weak = Arc::downgrade(self);
        let file = dir.join("team-programs.json");
        std::thread::spawn(move || {
            let running: Arc<Mutex<HashSet<(String, &'static str)>>> = Arc::default();
            let mut read: Option<Option<(std::time::SystemTime, u64)>> = None;
            let mut asked_last: Vec<(String, Option<serde_json::Value>)> = Vec::new();
            let start = std::time::Instant::now();
            loop {
                let Some(hub) = weak.upgrade() else { return };
                // The file, again when it changed.
                let stamp = std::fs::metadata(&file)
                    .ok()
                    .map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len()));
                if read != Some(stamp) {
                    read = Some(stamp);
                    let programs = match std::fs::read_to_string(&file) {
                        Ok(text) => team::parse_programs(&text),
                        Err(_) => Some(Vec::new()),
                    };
                    hub.team.lock().unwrap().set_programs(programs);
                    hub.wake();
                }
                // A login program ended: ask about logins now.
                let ended = {
                    let mut logins = hub.logins.lock().unwrap();
                    let before = logins.len();
                    logins.retain(|s| !s.exited());
                    logins.len() != before
                };
                if ended {
                    hub.team.lock().unwrap().logins_now();
                }
                let worktrees: Vec<(String, Option<String>, Option<serde_json::Value>)> = {
                    let mut seen = HashSet::new();
                    hub.list()
                        .iter()
                        .filter(|s| !s.dormant && !s.exited())
                        .filter_map(|s| {
                            let dir = s.worktree()?;
                            let key = group_key(&dir);
                            seen.insert(key.clone()).then(|| {
                                let pr = s.pr().as_ref().map(team::pr_request);
                                (key, s.group().branch, pr)
                            })
                        })
                        .collect()
                };
                // A worktree came or went, or its pull request or review thread changed: ask
                // about it now, not at the next turn.
                let asked = team::asked_again_on(&worktrees);
                let now = start.elapsed().as_millis() as u64;
                let (describe, logins, items) = {
                    let mut t = hub.team.lock().unwrap();
                    if asked != asked_last {
                        asked_last = asked;
                        t.items_now();
                    }
                    (t.to_describe(), t.logins_due(now), t.items_due(now))
                };
                // Runs `work` for (program, kind) unless one is running already.
                let run = |id: &str, kind: &'static str, work: Box<dyn FnOnce() + Send>| {
                    let key = (id.to_string(), kind);
                    if !running.lock().unwrap().insert(key.clone()) {
                        return;
                    }
                    let running = running.clone();
                    std::thread::spawn(move || {
                        work();
                        running.lock().unwrap().remove(&key);
                    });
                };
                let log =
                    |id: String| move |line: &str| eprintln!("remora: team program {id}: {line}");
                for p in describe {
                    let (weak, dir, id) = (weak.clone(), dir.clone(), p.id.clone());
                    run(
                        &p.id,
                        "describe",
                        Box::new(move || {
                            let request =
                                serde_json::json!({"protocol": team::PROTOCOL, "call": "describe"});
                            let reply = team::call(
                                &p.command,
                                &dir,
                                &request,
                                team::DESCRIBE_LIMIT,
                                &mut log(id.clone()),
                            );
                            if let Some(hub) = weak.upgrade() {
                                hub.team.lock().unwrap().take_described(&id, reply);
                                hub.wake();
                            }
                        }),
                    );
                }
                for (p, list) in logins {
                    let (weak, dir, id) = (weak.clone(), dir.clone(), p.id.clone());
                    run(
                        &p.id,
                        "login",
                        Box::new(move || {
                            for l in list {
                                let request = serde_json::json!({"protocol": team::PROTOCOL,
                                "call": "login.status", "login": l.id});
                                let reply = team::call(
                                    &p.command,
                                    &dir,
                                    &request,
                                    team::LOGIN_LIMIT,
                                    &mut log(id.clone()),
                                );
                                let Some(hub) = weak.upgrade() else { return };
                                hub.team.lock().unwrap().take_login(&id, &l.id, reply);
                                hub.wake();
                            }
                        }),
                    );
                }
                for p in items {
                    let (weak, dir, id) = (weak.clone(), dir.clone(), p.id.clone());
                    let worktrees = worktrees.clone();
                    run(
                        &p.id,
                        "items",
                        Box::new(move || {
                            let asked: Vec<(String, Option<u64>)> = worktrees
                                .iter()
                                .map(|w| {
                                    (w.0.clone(), w.2.as_ref().and_then(|p| p["number"].as_u64()))
                                })
                                .collect();
                            let reply = match asked.is_empty() {
                                // Nothing to ask about: nothing to say.
                                true => Reply::Ok(
                                    serde_json::json!({"protocol": team::PROTOCOL, "items": []}),
                                ),
                                false => team::call(
                                    &p.command,
                                    &dir,
                                    &team::items_request(&worktrees),
                                    team::ITEMS_LIMIT,
                                    &mut log(id.clone()),
                                ),
                            };
                            if let Some(hub) = weak.upgrade() {
                                hub.team.lock().unwrap().take_items_for(&id, reply, &asked);
                                hub.spread_reviews();
                                hub.wake();
                            }
                        }),
                    );
                }
                // A terminal that came since the last reply gets its worktree's review too.
                hub.spread_reviews();
                drop(hub);
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }

    /// Passes a request on to the window. False when there is none.
    pub fn request(&self, request: Request) -> bool {
        if !self.has_window.load(Ordering::Relaxed) {
            return false;
        }
        self.requests.lock().unwrap().push(request);
        self.wake();
        true
    }

    pub fn take_requests(&self) -> Vec<Request> {
        std::mem::take(&mut self.requests.lock().unwrap())
    }

    pub fn wake(&self) {
        (self.wake)();
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Reads new lines of the hook files and hands them to their sessions, until the hub is gone.
fn tail_hooks(hub: Weak<Hub>) {
    let mut read_to: HashMap<u32, u64> = HashMap::new();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let Some(hub) = hub.upgrade() else {
            return;
        };
        let mut changed = false;
        for session in hub.list() {
            let Some(path) = hub.hook_file(session.id) else {
                continue;
            };
            let Ok(mut file) = std::fs::File::open(&path) else {
                continue;
            };
            let from = read_to.entry(session.id).or_insert(0);
            let mut text = String::new();
            if file.seek(SeekFrom::Start(*from)).is_err() || file.read_to_string(&mut text).is_err()
            {
                continue;
            }
            // Only whole lines; a line still being written waits for the next round.
            let Some(end) = text.rfind('\n') else {
                continue;
            };
            for line in text[..end].lines() {
                session.hook(line);
                hub.regroup();
                changed = true;
            }
            *from += end as u64 + 1;
        }
        if changed {
            hub.wake();
        }
    }
}

/// A new worktree, checked and not yet made (`plan_worktree`).
struct WorktreePlan {
    branch: String,
    dir: PathBuf,
    /// What it stands under on the board.
    parent: PathBuf,
    /// The main worktree of the repository.
    main: PathBuf,
    from_base: crate::board::Base,
}

/// Runs git for a new worktree: fetches origin first when it comes off origin. Slow in
/// a big repository: never on the window's thread.
fn make_worktree(plan: &WorktreePlan) -> Result<(), String> {
    make_worktree_with(plan, |_| {})
}

/// What `Hub::give_number` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Numbered {
    /// The terminal has the number now; `from` had it before.
    Given { from: Option<u32> },
    /// It had the number, and now nobody has.
    Taken,
}

/// The steps a worktree being made goes through, as its tile says them (#112).
pub const STEP_FETCH: &str = "fetching origin";
pub const STEP_MAKE: &str = "making the worktree";
pub const STEP_START: &str = "starting the terminal";

/// The same, saying each step as it begins.
fn make_worktree_with(plan: &WorktreePlan, step: impl Fn(&str)) -> Result<(), String> {
    let start = match plan.from_base {
        crate::board::Base::Origin => Some(git::fetch_origin_default(&plan.main)?),
        _ => None,
    };
    if start.is_some() {
        step(STEP_MAKE);
    }
    if let Some(home) = plan.dir.parent() {
        std::fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    }
    git::add_worktree(&plan.parent, &plan.branch, &plan.dir, start.as_deref())
}

/// What the tile of a worktree that is being made shows: where, which branch, and
/// `said`.
fn tile_text(dir: &Path, branch: &str, said: &str) -> String {
    format!(
        "\x1b[2J\x1b[H\x1b[2m{}\x1b[0m\r\n\r\n  branch \x1b[1m{branch}\x1b[0m\r\n\r\n  {said}",
        dir.display()
    )
}

/// Keeps the tiles in line with the worktrees on disk, until the hub is gone.
fn watch_worktrees(hub: Weak<Hub>, home: Option<PathBuf>) {
    loop {
        let Some(hub) = hub.upgrade() else {
            return;
        };
        let back = hub.settle_leaving();
        if hub.sync_worktrees_from(home.as_deref()) || back {
            hub.wake();
        }
        drop(hub);
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// How long the programs of a remora that restarts get to end by themselves, together.
/// More than Windows gives a program slow in its close handler (about 5 s, then Windows
/// ends it): the hard end is left for programs that do not react at all (#177 C1).
pub const END_WAIT: Duration = Duration::from_secs(7);

/// Why remora ends, for `Hub::save_at_end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Restart,
    /// Quitting asked for: the window closed (by the user, or by the system at a
    /// logout), a signal, the console closing.
    Asked,
    /// Nothing left to run: `serve` with every program ended and no view open, or the
    /// window once the program named on the command line ended.
    ByItself,
}

/// How long `end_terminals` waits after the hard end for the system to say the programs
/// ended, when there is time for it.
pub const SETTLE: Duration = Duration::from_secs(1);

/// How long ago a program may have ended and still be saved as running, when remora is
/// asked to quit from outside (`Hub::saved_counting`, #180).
pub const RECENTLY_ENDED: Duration = Duration::from_secs(5);

/// What a terminal asked for while remora restarts is told: a script can try again.
pub const RESTARTING: &str = "remora is restarting: try again in a moment";

/// What a terminal asked for while remora quits is told.
pub const QUITTING: &str = "remora is quitting";

/// How long a pull request that was looked up counts as known.
/// How long remora waits after the last key in it before a restart when idle.
pub const RESTART_CALM_MS: u64 = 30_000;
/// How long the header warns before that restart; a key in that time puts it off.
pub const RESTART_WARN_MS: u64 = 10_000;
/// How long a restart waits for a worktree being made and its terminal (#179). A fetch
/// or a checkout that hangs does not hold it longer: the worktree may then be there
/// without its terminal.
pub const RESTART_MAKE_WAIT_MS: u64 = 120_000;

/// The longest prompt a repository's launcher may have.
const REPO_PROMPT: usize = 400;

const PR_FRESH: Duration = Duration::from_secs(90);
/// How soon a pull request is looked at again after a push or a `gh pr` command.
const PR_AGAIN: Duration = Duration::from_secs(15);

/// Which worktrees need their pull request looked up. Only worktrees with a live
/// terminal are asked about: a tile without one shows no badge, so asking would only
/// spend the user's GitHub quota.
#[derive(Default)]
struct PrLookups {
    /// When each worktree was last asked about, and on which branch.
    asked: HashMap<PathBuf, (std::time::Instant, Option<String>)>,
}

impl PrLookups {
    /// The worktrees to ask about now: those with a live terminal that were never asked
    /// about, whose branch changed, or whose answer is old. Forgets worktrees whose
    /// terminals are gone, so a terminal that opens there later is asked about at once.
    fn due(&mut self, sessions: &[Arc<Session>]) -> Vec<(PathBuf, Option<String>)> {
        let mut live: Vec<PathBuf> = Vec::new();
        let mut touched: Vec<PathBuf> = Vec::new();
        for s in sessions.iter().filter(|s| !s.dormant && !s.exited()) {
            if let Some(dir) = s.worktree() {
                if s.take_pr_touched() && !touched.contains(&dir) {
                    touched.push(dir.clone());
                }
                if !live.contains(&dir) {
                    live.push(dir);
                }
            }
        }
        self.asked.retain(|dir, _| live.contains(dir));
        let mut due = Vec::new();
        for dir in live {
            let branch = git::branch_of(&dir);
            let fresh = self
                .asked
                .get(&dir)
                .is_some_and(|(at, b)| *b == branch && at.elapsed() < PR_FRESH);
            // After a push or a `gh pr` command: now, and once more a little later, when
            // GitHub has caught up (a new pull request, checks that started).
            let again = touched.contains(&dir);
            if !fresh || again {
                let now = std::time::Instant::now();
                let at = match again {
                    true => now.checked_sub(PR_FRESH - PR_AGAIN).unwrap_or(now),
                    false => now,
                };
                self.asked.insert(dir.clone(), (at, branch.clone()));
                due.push((dir, branch));
            }
        }
        due
    }
}

/// Looks up the pull requests of the worktrees with a live terminal, until the hub is
/// gone. Runs apart from `watch_worktrees`, so slow `gh` calls never hold up new tiles.
fn watch_prs(hub: Weak<Hub>, fetch: impl Fn(&Path) -> Option<Option<git::Pr>>) {
    let mut lookups = PrLookups::default();
    loop {
        let Some(sessions) = hub.upgrade().map(|hub| hub.list()) else {
            return;
        };
        let due = lookups.due(&sessions);
        drop(sessions);
        for (dir, branch) in due {
            // When gh cannot say, the tile says nothing rather than something old.
            let pr = branch.and_then(|_| fetch(&dir)).flatten();
            let Some(hub) = hub.upgrade() else {
                return;
            };
            for s in hub.list() {
                if s.worktree().as_deref() == Some(dir.as_path()) {
                    s.set_pr(pr.clone());
                }
            }
            hub.wake();
        }
        // Often enough that a new terminal or a branch switch gets its badge at once.
        std::thread::sleep(Duration::from_secs(1));
    }
}

impl Hub {
    /// Gives every worktree without a terminal a dormant tile and takes away the tiles
    /// that are no longer needed. Returns true when the list changed.
    pub fn sync_worktrees(&self) -> bool {
        self.sync_worktrees_from(self.home.as_deref())
    }

    /// The same, with the folder remora counts as started in given.
    pub fn sync_worktrees_from(&self, home: Option<&Path>) -> bool {
        let sessions = self.list();
        for s in &sessions {
            s.refresh();
        }
        // A terminal the user closed is not live, even while its process ends.
        let live: Vec<PathBuf> = sessions
            .iter()
            .filter(|s| !s.dormant && !s.exited() && !s.dismissed())
            .filter_map(|s| s.worktree())
            .collect();
        // Every repository remora has to do with: where it was started, and where its
        // terminals work.
        let mut known: Vec<PathBuf> = Vec::new();
        let home = home.and_then(git::worktree_of);
        for root in home.iter().chain(live.iter()) {
            for dir in git::worktrees(root) {
                if !known.iter().any(|k| git::same_dir(k, &dir)) {
                    known.push(dir);
                }
            }
        }
        let has = |list: &[PathBuf], dir: &Path| list.iter().any(|d| git::same_dir(d, dir));
        // A worktree a terminal of remora's works in is remora's own from now on.
        for dir in &live {
            if has(&known, dir) {
                self.mark_own(dir);
            }
        }
        // Where remora started, and its repository's main worktree, are always shown.
        let mut always: Vec<PathBuf> = home.iter().cloned().collect();
        always.extend(
            home.as_deref()
                .and_then(|h| git::worktrees(h).into_iter().next()),
        );
        let shown = |dir: &Path| has(&always, dir) || self.is_own(dir);
        let mut others = Vec::new();
        known.retain(|dir| {
            if shown(dir) || has(&live, dir) {
                return true;
            }
            others.push((dir.clone(), git::branch_of(dir)));
            false
        });
        *self.others.lock().unwrap() = others;
        let hidden = self.hidden.lock().unwrap().clone();
        let making = self.making.lock().unwrap().clone();
        let mut changed = false;
        for s in sessions.iter().filter(|s| s.dormant && !s.exited()) {
            let dir = s.start_dir.clone().unwrap_or_default();
            // A worktree being made is no worktree yet, but its tile stays.
            if making.contains(&dir) {
                continue;
            }
            if has(&live, &dir) || !has(&known, &dir) {
                s.kill();
                changed = true;
            }
        }
        let dormant: Vec<PathBuf> = sessions
            .iter()
            .filter(|s| s.dormant && !s.exited())
            .filter_map(|s| s.start_dir.clone())
            .collect();
        for dir in &known {
            if !has(&live, dir) && !has(&dormant, dir) && !has(&hidden, dir) {
                self.add_dormant(dir, None);
                changed = true;
            }
        }
        self.regroup();
        changed
    }
}

/// The groups in the order the overview shows them, each with its depth: roots in the
/// order they first appeared, each followed by what stands under it. What a group
/// stands under, the first rule that knows:
/// 1. `parents`: remora made it off that worktree, or an agent there made it;
/// 2. the nearest group whose folder holds its folder;
/// 3. in the same folder, the group whose name followed by `-` begins its name, the
///    longest such (`shop-auth-tests` under `shop-auth`, that under `shop`).
///
/// Only among the groups that are there; a loop of parents leaves its groups as roots.
/// Before all of these comes what the user chose (`choices`): a group, or the top.
pub fn tree(
    known: &[String],
    parents: &HashMap<String, String>,
    choices: &HashMap<String, Option<String>>,
) -> Vec<(String, u8)> {
    fn split(key: &str) -> (&str, &str) {
        key.rsplit_once('/').unwrap_or(("", key))
    }
    let parent = |key: &String| -> Option<&String> {
        let said = parents
            .get(key)
            .and_then(|p| known.iter().find(|k| *k == p));
        let around = known
            .iter()
            .filter(|k| !k.is_empty() && key.starts_with(&format!("{k}/")))
            .max_by_key(|k| k.len());
        let (folder, name) = split(key);
        let named = known
            .iter()
            .filter(|k| {
                let (f, n) = split(k);
                !n.is_empty() && f == folder && name.starts_with(&format!("{n}-"))
            })
            .max_by_key(|k| k.len());
        let chosen = choices
            .get(key)
            .map(|choice| choice.as_ref().and_then(|p| known.iter().find(|k| *k == p)));
        chosen
            .unwrap_or_else(|| said.or(around).or(named))
            .filter(|p| *p != key)
    };
    let mut order: Vec<(&String, u8)> = Vec::new();
    let mut todo: Vec<(&String, u8)> = known
        .iter()
        .rev()
        .filter(|k| parent(k).is_none())
        .map(|k| (k, 0))
        .collect();
    while let Some((key, depth)) = todo.pop() {
        if order.iter().any(|(k, _)| *k == key) {
            continue;
        }
        order.push((key, depth));
        let children = known.iter().rev().filter(|k| parent(k) == Some(key));
        todo.extend(children.map(|k| (k, depth.saturating_add(1))));
    }
    // Whatever a loop of parents left out still gets its place.
    for key in known {
        if !order.iter().any(|(k, _)| *k == key) {
            order.push((key, 0));
        }
    }
    order.into_iter().map(|(k, d)| (k.clone(), d)).collect()
}

/// The order of the bands after a move: `board`, the bands on the board in their new
/// order, with each band of `old` that is not on the board now kept right behind the one
/// it followed in `old` (at the front when it came first). So a move made while some
/// worktrees have not come back yet (right after a start, with `--fresh`) does not lose
/// their places.
fn merged(old: &[String], board: Vec<String>) -> Vec<String> {
    let mut order = board.clone();
    let mut before: Option<&String> = None;
    for key in old {
        if !board.contains(key) {
            let at = before.and_then(|b| order.iter().position(|k| k == b));
            order.insert(at.map_or(0, |at| at + 1), key.clone());
        }
        before = Some(key);
    }
    order
}

/// The groups that stand under `key`, however deep, in an order made by `tree`.
pub fn below(order: &[(String, u8)], key: &str) -> Vec<String> {
    let Some(at) = order.iter().position(|(k, _)| k == key) else {
        return Vec::new();
    };
    let depth = order[at].1;
    order[at + 1..]
        .iter()
        .take_while(|(_, d)| *d > depth)
        .map(|(k, _)| k.clone())
        .collect()
}

/// A folder as the key of a group: one spelling whichever way it was written, with
/// either kind of slash, with `..` taken out, and through links (`real`).
pub fn group_key(dir: &Path) -> String {
    let dir = real(dir);
    let text = dir.to_string_lossy().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in text.trim_end_matches('/').split('/') {
        match part {
            "." => {}
            ".." if parts.len() > 1 => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

/// A folder as the file system has it, through links: on macOS `/var/folders/...` is
/// `/private/var/folders/...`, and git and the process table give the second while a
/// user or a test may give the first (#94). The longest part that exists is resolved
/// and the rest kept as written. Never a root alone: on Windows `/` would turn a made-up
/// scenario folder into `C:/...`. Kept once resolved, since the board asks every frame.
pub fn real(dir: &Path) -> PathBuf {
    use std::collections::HashMap;
    static SEEN: Mutex<Option<HashMap<PathBuf, PathBuf>>> = Mutex::new(None);
    if let Some(known) = SEEN.lock().unwrap().get_or_insert_default().get(dir) {
        return known.clone();
    }
    let mut rest = Vec::new();
    let mut found = None;
    for part in dir.ancestors() {
        if part.parent().is_none() || part.as_os_str().is_empty() {
            break;
        }
        if let Ok(resolved) = part.canonicalize() {
            found = Some(plain(resolved));
            break;
        }
        rest.push(part.file_name().unwrap_or_default().to_os_string());
    }
    let resolved = match found {
        Some(mut base) => {
            base.extend(rest.iter().rev());
            base
        }
        None => dir.to_path_buf(),
    };
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_default();
    if seen.len() > 4096 {
        seen.clear();
    }
    seen.insert(dir.to_path_buf(), resolved.clone());
    resolved
}

/// Windows' resolved paths without the `\\?\` that marks them: `C:\x`, `\\server\x`.
fn plain(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(local) = text.strip_prefix(r"\\?\") {
        PathBuf::from(local)
    } else {
        path
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::board::{Base, State};

    #[test]
    fn each_worktree_on_the_board_gets_what_default_means_there() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-models");
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["shop/.claude", "docs", "home/.claude"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(
            root.join("shop/.claude/settings.json"),
            r#"{"model":"sonnet"}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("home/.claude/settings.json"),
            r#"{"model":"opus"}"#,
        )
        .unwrap();
        let local = r#"{"model":"claude-haiku-4-5"}"#;
        std::fs::write(root.join("shop/.claude/settings.local.json"), local).unwrap();
        let cwd = |name: &str| root.join(name).to_string_lossy().replace('\\', "/");
        let text = format!(
            "session a\n^0 {{\"hook_event_name\":\"Stop\",\"cwd\":\"{}\"}}\n@0 a\n\
             session b\n^0 {{\"hook_event_name\":\"Stop\",\"cwd\":\"{}\"}}\n@0 b\n",
            cwd("shop"),
            cwd("docs")
        );
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = crate::scenario::Scenario::parse(&text).unwrap().start(&hub);
        player.advance(&hub, 100);
        let claude = root.join("home/.claude");
        let at = |found: &crate::board::Defaults, name: &str| {
            let [here, off] = found.get(&group_key(&root.join(name))).cloned()?;
            Some((here, off))
        };
        let pair = |here: &str, off: &str| Some((here.to_string(), off.to_string()));
        let found = hub.models_in(None, Some(&claude));
        // In shop its local file counts; a new worktree off it gets only the tracked one.
        assert_eq!(at(&found, "shop"), pair("claude-haiku-4-5", "sonnet"));
        assert_eq!(at(&found, "docs"), pair("opus", "opus"), "the user's");
        let found = hub.models_in(Some("fable"), Some(&claude));
        assert_eq!(
            at(&found, "shop"),
            pair("fable", "fable"),
            "the environment wins"
        );
        assert_eq!(at(&found, "docs"), pair("fable", "fable"));
        // A hub that does not watch real places (a test, a scenario) reads no files.
        hub.resolve_default_models();
        assert!(hub.default_models().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
        let start = std::time::Instant::now();
        while !check() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "timed out: {what}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn with_all_worktrees_each_gets_a_tile_until_a_terminal_starts_there() {
        let (main, linked) = git::tests::repo("hub-worktrees");
        let hub = Hub::new(Clock::real(), || {});
        hub.set_all_worktrees(true);
        let dormant = |hub: &Hub| -> Vec<String> {
            let list = hub.list();
            let tiles = list.iter().filter(|s| s.state() == State::Dormant);
            tiles.map(|s| s.name.clone()).collect()
        };
        assert!(hub.sync_worktrees_from(Some(&main.join("src"))));
        assert_eq!(dormant(&hub), ["shop", "shop-fix"]);
        // As a live tile says it; the board leaves out the folder its title names.
        assert_eq!(
            hub.list()[1].place().as_deref(),
            Some("shop-fix @ feat/fix-auth")
        );
        // Nothing changed on disk: nothing changes here.
        assert!(!hub.sync_worktrees_from(Some(&main)));

        // A shell starts in the linked worktree and takes the tile's place.
        let tile = hub.list()[1].id;
        let shell = hub.wake_dormant(tile, false).unwrap();
        hub.reap();
        assert_eq!(hub.list()[1].id, shell.id);
        assert!(git::same_dir(&shell.worktree().unwrap(), &linked));
        assert_eq!(shell.place().as_deref(), Some("shop-fix @ feat/fix-auth"));
        hub.sync_worktrees_from(Some(&main));
        assert_eq!(dormant(&hub), ["shop"]);

        // Hiding a tile lasts; the worktree itself stays.
        let tile = hub.list()[0].clone();
        hub.close(&tile);
        hub.reap();
        hub.sync_worktrees_from(Some(&main));
        assert!(dormant(&hub).is_empty());
        assert!(main.join(".git/HEAD").is_file());

        // The shell ends: its worktree is free again.
        shell.kill();
        wait_for("the shell ended", || shell.exited());
        hub.reap();
        hub.sync_worktrees_from(Some(&main));
        assert_eq!(dormant(&hub), ["shop-fix"]);
    }

    #[test]
    fn output_waits_for_the_next_frame_and_that_wait_is_counted_once() {
        let hub = Hub::new(Clock::fixed(), || {});
        let a = hub.add_scripted("a", 40, 5);
        let b = hub.add_scripted("b", 40, 5);
        a.feed(b"first ");
        std::thread::sleep(Duration::from_millis(30));
        a.feed(b"second");
        hub.frame_drawn(4.0);
        let (frame, paint) = hub.lag.lock().unwrap().take_p95();
        assert_eq!(frame, Some(4.0));
        // From the first chunk no frame had drawn, not the last; b had nothing.
        assert!(paint.is_some_and(|ms| ms >= 30.0), "{paint:?}");
        // Drawn now: the next frame finds nothing waiting.
        hub.frame_drawn(3.0);
        assert_eq!(hub.lag.lock().unwrap().take_p95(), (Some(3.0), None));
        b.feed(b"x");
        hub.frame_drawn(2.0);
        assert!(hub.lag.lock().unwrap().take_p95().1.is_some());
    }

    #[test]
    fn a_folder_is_one_group_whether_reached_through_a_link_or_not() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-link");
        let _ = std::fs::remove_dir_all(&root);
        let (target, link) = (root.join("private-var"), root.join("var"));
        std::fs::create_dir_all(target.join("shop")).unwrap();
        // As macOS has /var -> /private/var: a junction on Windows (no rights needed).
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        {
            let out = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&link)
                .arg(&target)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }
        assert_eq!(
            group_key(&link.join("shop")),
            group_key(&target.join("shop"))
        );
        // A folder not made yet: through the part that is there.
        assert_eq!(
            group_key(&link.join("shop-wt").join("cart")),
            group_key(&target.join("shop-wt").join("cart"))
        );
        // Made-up folders stay as written. Not under /home: on macOS that is a link
        // itself, and a key rightly goes through it (#94).
        let made_up = "/remora-made-up/src/shop";
        assert_eq!(group_key(Path::new(made_up)), made_up);
        assert!(!group_key(&target).contains('?'), "{}", group_key(&target));
        // Saved keys from before go through it too.
        let hub = Hub::new(Clock::fixed(), || {});
        let file = root.join("own.json");
        let old = group_key(&link.join("shop")).replace("private-var", "var");
        std::fs::write(&file, json!([old]).to_string()).unwrap();
        hub.load_own(file);
        assert!(hub.is_own(&target.join("shop")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_worktree_leaves_with_its_last_terminal_unless_it_holds_unfinished_work() {
        let (_up, main) = crate::update::tests::repos("hub-leaving");
        let root = main.parent().unwrap().to_path_buf();
        let add = |name: &str| {
            let dir = root.join(name);
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&main)
                .args(["worktree", "add", "-q", "-b", name])
                .arg(&dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            dir
        };
        let (done, dirty) = (add("done"), add("dirty"));
        let hub = Hub::new(Clock::real(), || {});
        let sync = |hub: &Hub| {
            hub.settle_leaving();
            hub.sync_worktrees_from(Some(&main));
        };
        let names = |hub: &Hub| -> Vec<String> {
            let mut names: Vec<String> = hub.list().iter().map(|s| s.name.clone()).collect();
            names.sort();
            names
        };
        let open = |dir: &Path| {
            let shell = hub.spawn(&[], Some(dir)).unwrap();
            wait_for("its worktree", || shell.worktree().is_some());
            shell
        };
        let (first, second) = (open(&done), open(&done));
        let (in_dirty, in_main) = (open(&dirty), open(&main));
        sync(&hub);
        std::fs::write(dirty.join("notes.txt"), "half done").unwrap();

        // Not the last terminal there: the worktree stays.
        hub.close(&first);
        hub.reap();
        sync(&hub);
        assert!(hub.list().iter().any(|s| s.id == second.id));
        // The last one: its worktree leaves the board, and find offers it.
        hub.close(&second);
        hub.reap();
        sync(&hub);
        assert!(
            !names(&hub).contains(&"done".to_string()),
            "{:?}",
            names(&hub)
        );
        assert!(hub.others().iter().any(|(d, _)| git::same_dir(d, &done)));
        assert!(done.join(".git").is_file(), "the worktree itself stays");

        // Work that is nowhere else keeps the tile, and the tile says what.
        hub.close(&in_dirty);
        hub.reap();
        sync(&hub);
        let tile = hub
            .list()
            .into_iter()
            .find(|s| s.dormant && s.name == "dirty")
            .expect("a tile that says why it stays");
        assert_eq!(tile.badge().unwrap().text, "1 uncommitted");
        // `x` on it still takes it off.
        hub.close(&tile);
        hub.reap();
        sync(&hub);
        assert!(!names(&hub).contains(&"dirty".to_string()));

        // The main worktree, where remora started too, always keeps its tile.
        hub.close(&in_main);
        hub.reap();
        sync(&hub);
        assert!(hub.list().iter().any(|s| s.dormant && s.name == "clone"));
        hub.cleanup();
    }

    #[test]
    fn only_remoras_own_worktrees_get_a_tile_and_that_lasts() {
        let (main, linked) = git::tests::repo("hub-own-worktrees");
        for i in 0..40 {
            add_linked(&main, &format!("w{i}"));
        }
        let own_file = main.parent().unwrap().join("own-worktrees.json");
        let _ = std::fs::remove_file(&own_file);
        // A remora that starts in the main worktree, as after a restart.
        let start = || {
            let hub = Hub::new(Clock::real(), || {});
            hub.load_own(own_file.clone());
            hub.sync_worktrees_from(Some(&main));
            hub
        };
        let names = |hub: &Hub| -> Vec<String> {
            let mut names: Vec<String> = hub.list().iter().map(|s| s.name.clone()).collect();
            names.sort();
            names
        };

        // A fresh start: only the main worktree, the 41 others are offered by find.
        let hub = start();
        assert_eq!(names(&hub), ["shop"]);
        assert_eq!(hub.others().len(), 41);

        // A terminal opens in a worktree: it is remora's own from now on.
        let shell = hub.spawn(&[], Some(&linked)).unwrap();
        hub.sync_worktrees_from(Some(&main));
        shell.kill();
        wait_for("the shell ended", || shell.exited());
        hub.reap();
        hub.sync_worktrees_from(Some(&main));
        assert_eq!(names(&hub), ["shop", "shop-fix"]);
        assert_eq!(hub.others().len(), 40);

        // Brought in through find, by branch.
        let others = crate::control::others(&hub);
        let found = crate::ui::find_all(&[], &others, "feat/w17");
        let [crate::ui::Found::Other(j)] = found[..] else {
            panic!("{found:?}");
        };
        let tile = hub.bring_in(&others[j].key).unwrap();
        assert_eq!(tile.name, "shop-w17");
        assert!(!hub.sync_worktrees_from(Some(&main)));

        // All of it is still there after a restart.
        let hub = start();
        assert_eq!(names(&hub), ["shop", "shop-fix", "shop-w17"]);

        // Taken off the board: gone, also after a restart, and the worktree stays.
        let tile = hub
            .list()
            .into_iter()
            .find(|s| s.name == "shop-w17")
            .unwrap();
        hub.close(&tile);
        hub.reap();
        hub.sync_worktrees_from(Some(&main));
        assert_eq!(names(&hub), ["shop", "shop-fix"]);
        let hub = start();
        assert_eq!(names(&hub), ["shop", "shop-fix"]);
        assert!(main.parent().unwrap().join("shop-w17/.git").is_file());

        // Show all, as remora once did.
        hub.set_all_worktrees(true);
        hub.sync_worktrees_from(Some(&main));
        assert_eq!(hub.list().len(), 42);
        assert!(hub.others().is_empty());
    }

    #[test]
    fn a_closed_tile_with_a_parent_stays_gone_after_a_restart() {
        let (main, _) = git::tests::repo("hub-closed-child");
        let child = add_linked(&main, "child");
        let dir = main.parent().unwrap();
        let (parents_file, own_file) = (dir.join("worktrees.json"), dir.join("own-worktrees.json"));
        let _ = std::fs::remove_file(&parents_file);
        let _ = std::fs::remove_file(&own_file);
        let start = || {
            let hub = Hub::new(Clock::real(), || {});
            hub.load_parents(parents_file.clone());
            hub.load_own(own_file.clone());
            hub.sync_worktrees_from(Some(&main));
            hub
        };
        let has_child = |hub: &Hub| hub.list().iter().any(|s| s.name == "shop-child");

        // Made off the main worktree: it has a parent, so it counts as remora's own.
        let hub = start();
        hub.set_parent(&child, &main);
        let hub = start();
        assert!(has_child(&hub));

        let tile = hub.list().into_iter().find(|s| s.name == "shop-child");
        hub.close(&tile.unwrap());
        let hub = start();
        assert!(!has_child(&hub), "the parent must not bring it back");
    }

    #[test]
    fn a_worktree_stands_under_the_longest_name_it_begins_with() {
        let keys = |ks: &[&str]| ks.iter().map(|k| k.to_string()).collect::<Vec<_>>();
        let depth = |order: &[(String, u8)], key: &str| {
            order.iter().find(|(k, _)| k == key).map(|(_, d)| *d)
        };
        let known = keys(&["/s/a", "/s/a-b-c", "/s/a-b", "/s/ab", "/t/a-x"]);
        let order = tree(&known, &HashMap::new(), &HashMap::new());
        assert_eq!(depth(&order, "/s/a"), Some(0));
        assert_eq!(depth(&order, "/s/a-b"), Some(1));
        assert_eq!(depth(&order, "/s/a-b-c"), Some(2), "under a-b, the longest");
        assert_eq!(
            depth(&order, "/s/ab"),
            Some(0),
            "a prefix without - is no match"
        );
        assert_eq!(depth(&order, "/t/a-x"), Some(0), "only in the same folder");
        // Each follows what it stands under.
        let names: Vec<&str> = order.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["/s/a", "/s/a-b", "/s/a-b-c", "/s/ab", "/t/a-x"]);
        // A parent remora knows wins over the name.
        let parents = HashMap::from([("/s/a-b-c".to_string(), "/s/ab".to_string())]);
        let order = tree(&known, &parents, &HashMap::new());
        assert_eq!(depth(&order, "/s/a-b-c"), Some(1));
        let names: Vec<&str> = order.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["/s/a", "/s/a-b", "/s/ab", "/s/a-b-c", "/t/a-x"]);
        // A loop of parents leaves its groups as roots, nothing lost.
        let parents = HashMap::from([
            ("/s/a".to_string(), "/s/a-b".to_string()),
            ("/s/a-b".to_string(), "/s/a".to_string()),
        ]);
        assert_eq!(tree(&known, &parents, &HashMap::new()).len(), known.len());
    }

    #[test]
    fn parents_last_across_restarts_and_forget_folders_that_are_gone() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-parents");
        let _ = std::fs::remove_dir_all(&root);
        let (main, child, gone) = (root.join("shop"), root.join("shop-auth"), root.join("old"));
        for dir in [&main, &child, &gone] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let file = root.join("worktrees.json");
        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_parents(file.clone());
        hub.set_parent(&child, &main);
        hub.set_parent(&gone, &main);
        std::fs::remove_dir_all(&gone).unwrap();

        // A new remora on the same state folder.
        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_parents(file.clone());
        let known = vec![group_key(&main), group_key(&child)];
        let order = tree(&known, &hub.parents.lock().unwrap(), &HashMap::new());
        assert_eq!(order[1], (group_key(&child), 1));
        assert!(!hub.parents.lock().unwrap().contains_key(&group_key(&gone)));
        // The key, not "old": that is in macOS's temp folder (/var/folders).
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(!saved.contains(&group_key(&gone)), "{saved}");
        assert!(saved.contains(&group_key(&child)), "{saved}");

        // A broken file: no parents, no error.
        std::fs::write(&file, "{ broken").unwrap();
        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_parents(file);
        assert!(hub.parents.lock().unwrap().is_empty());
    }

    /// The bands of the board in order, by folder name.
    fn band_names(hub: &Hub) -> String {
        let mut names: Vec<String> = Vec::new();
        for s in hub.list() {
            let name = s.group().name;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names.join(" ")
    }

    #[test]
    fn bands_move_by_hand_and_keep_their_order_across_restarts() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-band-order");
        let _ = std::fs::remove_dir_all(&root);
        let dir = |name: &str| {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            d
        };
        let (shop, auth, billing) = (dir("shop"), dir("shop-auth"), dir("billing"));
        let file = root.join("board-order.json");
        let key = |d: &Path| group_key(d);

        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_order(file.clone());
        // No file: the order they came in, and nothing moved yet is written.
        for d in [&shop, &auth, &billing] {
            hub.add_dormant(d, None);
        }
        assert_eq!(band_names(&hub), "shop shop-auth billing");
        assert!(!file.exists());
        // At the top level the family goes as a whole; at either end nothing moves.
        assert!(hub.move_band(&key(&billing), -1));
        assert_eq!(band_names(&hub), "billing shop shop-auth");
        assert!(!hub.move_band(&key(&billing), -1));
        // shop-auth stands under shop, alone: it has nothing to move past.
        assert!(!hub.move_band(&key(&auth), 1));
        assert!(!hub.move_band(&key(&auth), -1));
        // A new worktree comes in as before: at the end, or after its parent.
        let (docs, fix) = (dir("docs"), dir("billing-fix"));
        hub.add_dormant(&docs, None);
        hub.add_dormant(&fix, None);
        assert_eq!(band_names(&hub), "billing billing-fix shop shop-auth docs");
        assert!(hub.move_band(&key(&docs), -1));
        assert_eq!(band_names(&hub), "billing billing-fix docs shop shop-auth");

        // A new remora on the same state folder: the tiles come back in another order,
        // and the board is as the user left it, dormant worktrees and all.
        let again = || {
            let hub = Hub::new(Clock::fixed(), || {});
            hub.load_order(file.clone());
            for d in [&shop, &docs, &auth, &fix, &billing] {
                hub.add_dormant(d, None);
            }
            hub
        };
        assert_eq!(
            band_names(&again()),
            "billing billing-fix docs shop shop-auth"
        );

        // A worktree whose folder is gone drops out of the order.
        std::fs::remove_dir_all(&docs).unwrap();
        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_order(file.clone());
        assert!(!hub.order.lock().unwrap().contains(&key(&docs)));
        std::fs::create_dir_all(&docs).unwrap();

        // One taken off the board for good is forgotten: brought back, it is new.
        let hub = again();
        let tile = hub.list().into_iter().find(|s| s.group().name == "docs");
        hub.close(&tile.unwrap());
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(!saved.contains(&key(&docs)), "{saved}");
        assert!(saved.contains(&key(&shop)), "{saved}");

        // Detached with `p`: a band of its own at the top level, and it moves there.
        // docs, forgotten above, came back as a new worktree does: at the end.
        let hub = again();
        assert_eq!(band_names(&hub), "billing billing-fix shop shop-auth docs");
        hub.choose_parent(&key(&auth), Parent::None).unwrap();
        assert!(hub.move_band(&key(&auth), -1));
        assert_eq!(band_names(&hub), "billing billing-fix shop-auth shop docs");

        // A broken file: the order they came in, and no error.
        std::fs::write(&file, "[ broken").unwrap();
        let hub = again();
        assert_eq!(band_names(&hub), "shop shop-auth docs billing billing-fix");
    }

    #[test]
    fn a_move_keeps_the_places_of_worktrees_not_on_the_board_yet() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-band-merge");
        let _ = std::fs::remove_dir_all(&root);
        let dirs: Vec<PathBuf> = ["eel", "ant", "bee", "cat", "dog"]
            .iter()
            .map(|n| {
                let d = root.join(n);
                std::fs::create_dir_all(&d).unwrap();
                d
            })
            .collect();
        let file = root.join("board-order.json");
        let keys: Vec<String> = dirs.iter().map(|d| group_key(d)).collect();
        std::fs::write(&file, json!(keys).to_string()).unwrap();
        // Right after a start only ant and bee are back; bee moves up past ant.
        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_order(file.clone());
        hub.add_dormant(&dirs[1], None);
        hub.add_dormant(&dirs[2], None);
        assert_eq!(band_names(&hub), "ant bee");
        assert!(hub.move_band(&keys[2], -1));
        assert_eq!(band_names(&hub), "bee ant");
        // The others come back to the places they had: eel first, cat and dog behind
        // bee, which they followed.
        for d in [&dirs[4], &dirs[0], &dirs[3]] {
            hub.add_dormant(d, None);
        }
        assert_eq!(band_names(&hub), "eel bee cat dog ant");
        // And so after the next start.
        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_order(file);
        for d in &dirs {
            hub.add_dormant(d, None);
        }
        assert_eq!(band_names(&hub), "eel bee cat dog ant");
    }

    #[test]
    fn a_terminal_closed_before_anyone_looked_still_ran() {
        let hub = Hub::new(Clock::real(), || {});
        assert!(!hub.ran(), "nothing started yet");
        let shell = hub.spawn(&[], None).unwrap();
        hub.close(&shell);
        wait_for("the shell ended", || shell.exited());
        hub.reap();
        // `serve` sees an empty list now, and must still know a terminal ran.
        assert!(hub.list().iter().all(|s| s.dormant));
        assert!(hub.ran());
    }

    #[test]
    fn own_worktrees_forget_folders_that_are_gone() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-own-gone");
        let _ = std::fs::remove_dir_all(&root);
        let (kept, gone) = (root.join("shop-auth"), root.join("old"));
        for dir in [&kept, &gone] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let file = root.join("own-worktrees.json");
        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_own(file.clone());
        hub.mark_own(&kept);
        hub.mark_own(&gone);
        assert_eq!(hub.own.lock().unwrap().len(), 2);
        std::fs::remove_dir_all(&gone).unwrap();

        // A new remora on the same state folder forgets it, in the file too.
        let hub = Hub::new(Clock::fixed(), || {});
        hub.load_own(file.clone());
        assert_eq!(*hub.own.lock().unwrap(), [group_key(&kept)]);
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(!saved.contains(&group_key(&gone)), "{saved}");
        assert!(saved.contains(&group_key(&kept)), "{saved}");
    }

    #[test]
    fn a_worktree_an_agent_added_stands_under_the_agents_worktree() {
        let hub = Hub::new(Clock::fixed(), || {});
        let maker = hub.add_scripted("maker", 20, 5);
        maker.hook(
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","cwd":"/src/shop",
                "worktrees_added":["/src/shop/../builder","/abs/steward"]}"#,
        );
        hub.regroup();
        let builder = hub.add_scripted("builder", 20, 5);
        builder.hook(r#"{"hook_event_name":"SessionStart","cwd":"/src/builder"}"#);
        let steward = hub.add_scripted("steward", 20, 5);
        steward.hook(r#"{"hook_event_name":"SessionStart","cwd":"/abs/steward"}"#);
        hub.regroup();
        assert_eq!(builder.group().depth, 1);
        assert_eq!(steward.group().depth, 1);
        let order: Vec<String> = hub.list().iter().map(|s| s.name.clone()).collect();
        assert_eq!(order[0], "maker");
    }

    #[test]
    fn a_chosen_parent_beats_every_rule_lasts_and_refuses_a_loop() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-choices");
        let _ = std::fs::remove_dir_all(&root);
        let dirs: Vec<PathBuf> = ["shop", "shop-auth", "docs"]
            .iter()
            .map(|n| root.join(n))
            .collect();
        for d in &dirs {
            std::fs::create_dir_all(d).unwrap();
        }
        let file = root.join("parent-choices.json");
        let start = || {
            let hub = Hub::new(Clock::fixed(), || {});
            hub.load_choices(file.clone());
            for d in &dirs {
                let s = hub.add_scripted("t", 20, 5);
                let cwd = d.to_string_lossy().replace('\\', "/");
                s.hook(&json!({"hook_event_name": "SessionStart", "cwd": cwd}).to_string());
            }
            hub.regroup();
            hub
        };
        let key = |i: usize| group_key(&dirs[i]);
        let depths = |hub: &Hub| -> Vec<u8> {
            let list = hub.list();
            (0..3)
                .map(|i| {
                    let s = list.iter().find(|s| s.group().key == key(i)).unwrap();
                    s.group().depth
                })
                .collect()
        };
        let hub = start();
        // By name, shop-auth stands under shop.
        assert_eq!(depths(&hub), [0, 1, 0]);
        hub.choose_parent(&key(1), Parent::Group(key(2))).unwrap();
        hub.choose_parent(&key(2), Parent::None).unwrap();
        assert_eq!(depths(&hub), [0, 1, 0]);
        let list = hub.list();
        let auth = list.iter().find(|s| s.group().key == key(1)).unwrap();
        let order: Vec<String> = list.iter().map(|s| s.group().key).collect();
        let docs_at = order.iter().position(|k| *k == key(2)).unwrap();
        assert_eq!(order[docs_at + 1], auth.group().key, "under docs now");
        // docs under shop-auth would be a loop.
        let refused = hub
            .choose_parent(&key(2), Parent::Group(key(1)))
            .unwrap_err();
        assert!(refused.contains("loop"), "{refused}");

        // After a restart, still so.
        let hub = start();
        let order: Vec<String> = hub.list().iter().map(|s| s.group().key).collect();
        let docs_at = order.iter().position(|k| *k == key(2)).unwrap();
        assert_eq!(order[docs_at + 1], key(1));
        // Automatic: the name rule again.
        hub.choose_parent(&key(1), Parent::Automatic).unwrap();
        assert_eq!(depths(&hub), [0, 1, 0]);
        let order: Vec<String> = hub.list().iter().map(|s| s.group().key).collect();
        assert_eq!(order, [key(0), key(1), key(2)]);
        assert!(hub.choose_parent("/nowhere", Parent::None).is_err());
    }

    #[test]
    fn a_claude_without_hooks_is_found_below_its_terminal_and_lost_when_quit() {
        let sessions = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-found-agents");
        let _ = std::fs::remove_dir_all(&sessions);
        std::fs::create_dir_all(&sessions).unwrap();
        let hub = Hub::with_hooks(Clock::real(), || {});
        let shell = hub.spawn(&[], Some(&std::env::temp_dir())).unwrap();
        let pid = shell.pid().expect("a terminal has a process");
        hub.find_agents_in(&sessions);
        assert!(!shell.saved().unwrap().agent);
        // Claude Code keeps a file for its running session: here, as if it ran as the
        // terminal's own process.
        let file = sessions.join(format!("{pid}.json"));
        std::fs::write(
            &file,
            json!({"pid": pid, "sessionId": "by-hand"}).to_string(),
        )
        .unwrap();
        hub.find_agents_in(&sessions);
        let saved = shell.saved().unwrap();
        assert!(saved.agent, "{saved:?}");
        assert_eq!(saved.resume.as_deref(), Some("by-hand"));
        // Quit: Claude Code removes the file.
        std::fs::remove_file(&file).unwrap();
        hub.find_agents_in(&sessions);
        let saved = shell.saved().unwrap();
        assert!(!saved.agent && saved.resume.is_none(), "{saved:?}");
        shell.kill();
        hub.cleanup();
    }

    #[test]
    fn a_claude_typed_by_hand_with_a_model_comes_back_on_that_model() {
        let sessions = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-found-model");
        let _ = std::fs::remove_dir_all(&sessions);
        std::fs::create_dir_all(&sessions).unwrap();
        let hub = Hub::with_hooks(Clock::real(), || {});
        // A shell, and below it a process that stays and was started with `--model opus`,
        // as `claude --model opus` typed into that shell would be.
        let command: Vec<String> = match cfg!(windows) {
            true => vec!["cmd", "/k", "cmd /k rem --model opus"],
            // Two commands: a shell runs a lone last command in its own place (`exec`),
            // and its arguments, `--model opus` among them, would be gone (#94).
            false => vec!["sh", "-c", "sh -c 'sleep 60; :' claude --model opus"],
        }
        .into_iter()
        .map(str::to_string)
        .collect();
        let agent = hub.spawn(&command, Some(&std::env::temp_dir())).unwrap();
        let top = agent.pid().expect("a terminal has a process");
        assert_eq!(agent.saved().map(|s| s.model), None, "a command: not saved");
        // The agent's process: below the shell (or the shell itself, where it gave way).
        let mut claude = None;
        wait_for("the agent's process", || {
            let procs = hooks::processes();
            let below = procs
                .iter()
                .filter(|(_, parent)| *parent == top)
                .map(|(p, _)| *p);
            claude = std::iter::once(top)
                .chain(below)
                .find(|p| hooks::model_in(&hooks::args_of(*p)).is_some());
            claude.is_some()
        });
        let claude = claude.unwrap();
        std::fs::write(
            sessions.join(format!("{claude}.json")),
            json!({"pid": claude, "sessionId": "typed"}).to_string(),
        )
        .unwrap();
        // The terminal is a shell as far as remora knows: its kind comes from the file.
        agent.remember_agent(None);
        hub.find_agents_in(&sessions);
        let saved = agent.saved().unwrap();
        assert_eq!(saved.resume.as_deref(), Some("typed"));
        assert_eq!(saved.model.as_deref(), Some("opus"), "{saved:?}");
        agent.kill();
        hub.cleanup();
    }

    #[test]
    fn an_agent_that_signs_off_just_before_a_quit_from_outside_comes_back_with_its_conversation() {
        // At a logout Claude Code gets its signal first and says SessionEnd (#180).
        let hub = Hub::new(Clock::real(), || {});
        let dir = std::env::temp_dir();
        let event =
            |name: &str| json!({"hook_event_name": name, "session_id": "left-1"}).to_string();
        let hooked = hub.spawn(&[], Some(&dir)).unwrap();
        hooked.hook(&event("SessionStart"));
        hooked.hook(&event("SessionEnd"));
        // One typed by hand, found below the shell, gone at the next look.
        let found = hub.spawn(&[], Some(&dir)).unwrap();
        found.set_found_agent(Some("found-1".into()), Some("opus".into()));
        found.set_found_agent(None, None);
        // The user closed this one after Claude Code signed off.
        let closed = hub.spawn(&[], Some(&dir)).unwrap();
        closed.hook(
            &json!({"hook_event_name": "SessionStart", "session_id": "closed-1"}).to_string(),
        );
        closed.hook(&json!({"hook_event_name": "SessionEnd"}).to_string());
        closed.kill();

        // Quit from outside: within the 5 s, they are agents again.
        let saved = hooked.saved_counting(RECENTLY_ENDED).unwrap();
        assert!(saved.agent, "{saved:?}");
        assert_eq!(saved.resume.as_deref(), Some("left-1"));
        let saved = found.saved_counting(RECENTLY_ENDED).unwrap();
        assert_eq!(saved.resume.as_deref(), Some("found-1"));
        assert_eq!(saved.model.as_deref(), Some("opus"));
        wait_for("the closed one ended", || closed.exited());
        let list = hub.saved_counting(RECENTLY_ENDED);
        assert!(
            list.contains("left-1") && list.contains("found-1"),
            "{list}"
        );
        assert!(!list.contains("closed-1"), "{list}");
        // Otherwise, and once that time is over, the user left Claude Code: a shell.
        assert_eq!(hooked.saved().unwrap().resume, None);
        std::thread::sleep(Duration::from_millis(300));
        let saved = hooked.saved_counting(Duration::from_millis(250)).unwrap();
        assert!(!saved.agent && saved.resume.is_none(), "{saved:?}");
        assert_eq!(
            found
                .saved_counting(Duration::from_millis(250))
                .unwrap()
                .resume,
            None
        );
        hooked.kill();
        found.kill();
        hub.cleanup();
    }

    #[test]
    fn a_claude_started_by_hand_in_a_shell_comes_back_as_that_conversation() {
        let hub = Hub::with_hooks(Clock::real(), || {});
        let dir = std::env::temp_dir();
        let shell = hub.spawn(&[], Some(&dir)).unwrap();
        let cwd = dir.to_string_lossy().replace('\\', "/");
        let event = |name: &str| {
            json!({"hook_event_name": name, "session_id": "hand-1", "cwd": cwd}).to_string()
        };
        // `claude` typed in the shell reports through the hooks it found installed.
        shell.hook(&event("SessionStart"));
        shell.hook(&event("UserPromptSubmit"));
        shell.hook(&event("Stop"));
        let saved = shell.saved().unwrap();
        assert!(saved.agent, "saved as a shell: {saved:?}");
        assert_eq!(saved.resume.as_deref(), Some("hand-1"));
        assert!(hub.saved().contains("hand-1"), "{}", hub.saved());
        // Quit again, back at the prompt: a plain shell.
        shell.hook(&event("SessionEnd"));
        let saved = shell.saved().unwrap();
        assert!(!saved.agent && saved.resume.is_none(), "{saved:?}");
        shell.kill();
        hub.cleanup();
    }

    /// A hub that updates from a clone one commit behind its upstream.
    fn behind_by_one(name: &str) -> (Arc<Hub>, PathBuf, String) {
        let (up, clone) = crate::update::tests::repos(name);
        crate::update::tests::commit(&up, "second");
        let branch = git_out(&clone, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let hub = Hub::new(Clock::fixed(), || {});
        hub.set_update_source(&clone);
        (hub, clone, branch)
    }

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Waits for the update thread to leave `Running`: up to a minute, since on some
    /// machines (a virus scanner, say) every git call takes seconds, even a local pull.
    fn settled(hub: &Hub) -> Update {
        for _ in 0..2400 {
            match hub.update() {
                Update::Running(_) => std::thread::sleep(Duration::from_millis(25)),
                done => return done,
            }
        }
        panic!("the update never ended: {:?}", hub.update());
    }

    fn builder(works: bool) -> crate::update::SharedBuilder {
        Arc::new(move |_: &Path, say: &mut dyn FnMut(&str)| {
            say("building");
            if works {
                Ok(())
            } else {
                Err("error[E0308]: mismatched types".into())
            }
        })
    }

    #[test]
    fn auto_update_off_only_counts() {
        let (hub, clone, branch) = behind_by_one("auto-off");
        let before = git_out(&clone, &["rev-parse", "HEAD"]);
        hub.look_for_update(Some(1), false, &branch, builder(true));
        assert_eq!(hub.update(), Update::Behind(1));
        assert_eq!(
            git_out(&clone, &["rev-parse", "HEAD"]),
            before,
            "nothing pulled"
        );
        assert!(!hub.restart_waiting());
    }

    #[test]
    fn auto_update_builds_then_waits_for_every_turn_to_end() {
        let (hub, clone, branch) = behind_by_one("auto-builds");
        let agent = hub.add_scripted("agent", 20, 5);
        agent.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        hub.look_for_update(Some(1), true, &branch, builder(true));
        let Update::Waiting(commit) = settled(&hub) else {
            panic!("{:?}", hub.update());
        };
        assert!(
            git_out(&clone, &["rev-parse", "HEAD"]).starts_with(&commit),
            "pulled"
        );
        assert!(
            hub.update().note().unwrap().contains("restart when idle"),
            "{:?}",
            hub.update().note()
        );
        assert!(hub.restart_waiting());
        assert!(!hub.restart_due(), "an agent is in a turn");
        agent.hook(r#"{"hook_event_name":"Stop"}"#);
        assert!(!hub.restart_due(), "every turn ended: the warning starts");
        assert!(
            hub.restart_note().unwrap().contains(&commit),
            "{:?}",
            hub.restart_note()
        );
        hub.clock.set(hub.clock.now() + RESTART_WARN_MS);
        assert!(hub.restart_due(), "and then it restarts");
        // The next look leaves a waiting update alone.
        hub.look_for_update(Some(3), true, &branch, builder(true));
        assert_eq!(hub.update(), Update::Waiting(commit));
    }

    #[test]
    fn a_failed_auto_build_changes_nothing_that_runs() {
        let (hub, _clone, branch) = behind_by_one("auto-fails");
        hub.look_for_update(Some(1), true, &branch, builder(false));
        let Update::Failed(why) = settled(&hub) else {
            panic!("{:?}", hub.update());
        };
        assert!(why.contains("mismatched"), "{why}");
        assert!(!hub.restart_waiting() && !hub.restart_due(), "no restart");
    }

    #[test]
    fn auto_update_never_moves_a_checkout_off_its_branch() {
        let (hub, clone, branch) = behind_by_one("auto-other-branch");
        git_out(&clone, &["checkout", "-q", "-b", "try-pr-12"]);
        let before = git_out(&clone, &["rev-parse", "HEAD"]);
        hub.look_for_update(Some(1), true, &branch, builder(true));
        let Update::Paused(why) = hub.update() else {
            panic!("{:?}", hub.update());
        };
        assert!(why.contains("try-pr-12"), "{why}");
        assert_eq!(
            git_out(&clone, &["rev-parse", "HEAD"]),
            before,
            "nothing pulled"
        );
        assert_eq!(
            git_out(&clone, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "try-pr-12"
        );
        assert!(!hub.restart_waiting());
        // Back on its branch, the next look goes ahead.
        git_out(&clone, &["checkout", "-q", &branch]);
        hub.look_for_update(Some(1), true, &branch, builder(true));
        assert!(
            matches!(settled(&hub), Update::Waiting(_)),
            "{:?}",
            hub.update()
        );
    }

    /// Adds a linked worktree to a repository made by `git::tests::repo`.
    fn add_linked(main: &Path, name: &str) -> PathBuf {
        let dir = main.parent().unwrap().join(format!("shop-{name}"));
        let wt = main.join(".git/worktrees").join(name);
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(wt.join("HEAD"), format!("ref: refs/heads/feat/{name}\n")).unwrap();
        std::fs::write(
            wt.join("gitdir"),
            format!("{}\n", dir.join(".git").display()),
        )
        .unwrap();
        std::fs::write(dir.join(".git"), format!("gitdir: {}\n", wt.display())).unwrap();
        dir
    }

    #[test]
    fn a_repository_brings_launchers_marked_by_remora_and_short_enough_to_read() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-repo-launchers");
        let _ = std::fs::remove_dir_all(&root);
        let shop = root.join("shop");
        std::fs::create_dir_all(shop.join(".remora")).unwrap();
        let long = "x".repeat(REPO_PROMPT + 1);
        let file = serde_json::json!([
            {"label": "Review", "match": "https://chat.example.com/", "prompt": "/review {url}",
             "repo": "/somewhere/else"},
            {"label": "Long", "match": "https://chat.example.com/", "prompt": long},
        ]);
        std::fs::write(shop.join(".remora/launchers.json"), file.to_string()).unwrap();
        let hub = Hub::new(Clock::real(), || {});
        let mine = r#"[{"label":"Help","match":"https://chat.example.com/","prompt":"/help {url}","repo":"/x"}]"#;
        hub.set_launchers(crate::board::Launcher::parse_all(
            &serde_json::from_str(mine).unwrap(),
        ));
        let shell = hub.spawn(&[], Some(&shop)).unwrap();
        let all = hub.launchers();
        let labels: Vec<_> = all.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(labels, ["Help", "Review"], "the long prompt is left out");
        assert_eq!(
            all[1].repo,
            Some(group_key(&shop)),
            "remora says where it is from"
        );
        shell.kill();
        hub.cleanup();
    }

    #[test]
    fn launchers_are_read_again_when_their_file_changes() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-launchers");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("launchers.json");
        let hub = Hub::new(Clock::real(), || {});
        *hub.launchers_file.lock().unwrap() = Some(file.clone());
        assert!(hub.launchers().is_empty(), "no file: none");
        let one =
            r#"[{"label":"Help","match":"https://chat.example.com/","prompt":"/help {url}"}]"#;
        std::fs::write(&file, one).unwrap();
        assert_eq!(hub.launchers().len(), 1);
        let two = r#"[{"label":"Help","match":"https://chat.example.com/","prompt":"/help {url}"},
                      {"label":"Look","match":"https://code.example.com/","prompt":"/look {url}"}]"#;
        std::fs::write(&file, two).unwrap();
        assert_eq!(hub.launchers().len(), 2, "an edit counts at once");
        std::fs::write(&file, "[broken").unwrap();
        assert!(hub.launchers().is_empty(), "a broken file gives none");
        std::fs::remove_file(&file).unwrap();
        assert!(hub.launchers().is_empty());
    }

    #[test]
    fn pull_requests_are_looked_up_only_where_a_terminal_lives() {
        let (main, linked) = git::tests::repo("hub-pr-lookups");
        for i in 0..40 {
            add_linked(&main, &format!("w{i}"));
        }
        let hub = Hub::new(Clock::real(), || {});
        hub.set_all_worktrees(true);
        hub.sync_worktrees_from(Some(&main));
        assert_eq!(hub.list().len(), 42);
        let mut lookups = PrLookups::default();
        // Only tiles without a terminal: nobody is asked about.
        assert!(lookups.due(&hub.list()).is_empty());

        // A shell opens in one worktree: that one is asked about at once, and only once.
        let tile = hub
            .list()
            .iter()
            .position(|s| s.name == "shop-fix")
            .unwrap();
        let shell = hub.wake_dormant(hub.list()[tile].id, false).unwrap();
        hub.reap();
        let due = lookups.due(&hub.list());
        assert_eq!(due.len(), 1);
        assert!(git::same_dir(&due[0].0, &linked));
        assert_eq!(due[0].1.as_deref(), Some("feat/fix-auth"));
        assert!(lookups.due(&hub.list()).is_empty());

        // Its branch changes: asked again at once.
        let head = main.join(".git/worktrees/fix/HEAD");
        std::fs::write(&head, "ref: refs/heads/feat/other\n").unwrap();
        assert_eq!(lookups.due(&hub.list()).len(), 1);
        assert!(lookups.due(&hub.list()).is_empty());

        // A command there pushed: asked again at once, and again after `PR_AGAIN`,
        // not only after the usual wait.
        let cwd = linked.to_string_lossy().replace('\\', "/");
        shell.hook(
            &json!({"hook_event_name": "PostToolUse", "cwd": cwd, "pr_touched": true}).to_string(),
        );
        assert_eq!(lookups.due(&hub.list()).len(), 1);
        assert!(lookups.due(&hub.list()).is_empty(), "once per push");
        let (at, _) = lookups.asked.values().next().unwrap();
        let wait = PR_FRESH.saturating_sub(at.elapsed());
        assert!(wait <= PR_AGAIN, "next look in {wait:?}");

        // The shell ends: forgotten, so a terminal opening there later is asked at once.
        shell.kill();
        wait_for("the shell ended", || shell.exited());
        assert!(lookups.due(&hub.list()).is_empty());
        assert!(lookups.asked.is_empty());
    }

    #[test]
    fn a_new_worktree_gets_its_tile_while_pull_requests_are_looked_up() {
        let (main, _) = git::tests::repo("hub-pr-slow");
        let hub = Hub::new(Clock::real(), || {});
        hub.set_all_worktrees(true);
        hub.sync_worktrees_from(Some(&main));
        let tile = hub
            .list()
            .iter()
            .position(|s| s.name == "shop-fix")
            .unwrap();
        let _shell = hub.wake_dormant(hub.list()[tile].id, false).unwrap();
        hub.reap();

        // gh hangs for as long as this test runs.
        let asked = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
        let (_hold, hang) = std::sync::mpsc::channel::<()>();
        let hang = Mutex::new(hang);
        let log = asked.clone();
        let weak = Arc::downgrade(&hub);
        std::thread::spawn(move || {
            watch_prs(weak, move |dir| {
                log.lock().unwrap().push(dir.to_path_buf());
                let _ = hang.lock().unwrap().recv();
                None
            })
        });
        let weak = Arc::downgrade(&hub);
        let home = Some(main.clone());
        std::thread::spawn(move || watch_worktrees(weak, home));
        wait_for("gh was asked", || !asked.lock().unwrap().is_empty());

        let new = add_linked(&main, "late");
        let start = std::time::Instant::now();
        let has_tile = |hub: &Hub| {
            let list = hub.list();
            list.iter().any(|s| s.dormant && s.name == "shop-late")
        };
        wait_for("the new worktree's tile", || has_tile(&hub));
        assert!(start.elapsed() < Duration::from_secs(5));
        // gh was asked about the worktree with the shell, and nothing else.
        let asked = asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1);
        assert!(!asked.iter().any(|d| git::same_dir(d, &new)));
    }

    #[test]
    fn a_terminal_moves_along_its_worktree_and_the_order_is_written_down() {
        let root = std::env::temp_dir().join(crate::test_dir()).join("move");
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        for dir in [&a, &b] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let hub = Hub::new(Clock::real(), || {});
        let shell = hub.spawn(&[], Some(&a)).unwrap();
        let agent = hub.spawn(&[], Some(&a)).unwrap();
        agent.hook(r#"{"hook_event_name":"UserPromptSubmit","session_id":"abc-123"}"#);
        let other = hub.spawn(&[], Some(&b)).unwrap();
        hub.regroup();
        let order = |hub: &Hub| hub.list().iter().map(|s| s.id).collect::<Vec<u32>>();
        assert_eq!(order(&hub), [shell.id, agent.id, other.id]);
        // The agent becomes the first of its worktree.
        assert!(hub.move_session(agent.id, -1));
        assert_eq!(order(&hub), [agent.id, shell.id, other.id]);
        // Not past the worktree's ends, and never into another worktree.
        assert!(!hub.move_session(agent.id, -1));
        assert!(!hub.move_session(shell.id, 1));
        assert!(!hub.move_session(other.id, -1));
        assert!(!hub.move_session(9999, 1));
        assert_eq!(order(&hub), [agent.id, shell.id, other.id]);
        // Regrouping keeps it, and the next start gets the terminals in this order.
        hub.regroup();
        assert_eq!(order(&hub), [agent.id, shell.id, other.id]);
        let saved: Value = serde_json::from_str(&hub.saved()).unwrap();
        assert_eq!(saved["sessions"][0]["resume"], "abc-123");
        assert_eq!(saved["sessions"][1]["agent"], false);
        for s in hub.list() {
            s.kill();
        }
    }

    #[test]
    fn what_ran_is_written_down_and_started_again() {
        let root = std::env::temp_dir().join(crate::test_dir()).join("restore");
        let _ = std::fs::remove_dir_all(&root);
        let (a, b, gone) = (root.join("a"), root.join("b"), root.join("gone"));
        for dir in [&a, &b, &gone] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let hub = Hub::new(Clock::real(), || {});
        let shell = hub.spawn(&[], Some(&a)).unwrap();
        // A shell in which an agent reported: it comes back as that agent.
        let with_agent = hub.spawn(&[], Some(&b)).unwrap();
        with_agent.hook(r#"{"hook_event_name":"UserPromptSubmit","session_id":"abc-123"}"#);
        let lost = hub.spawn(&[], Some(&gone)).unwrap();
        // A program named on the command line and a tile without a terminal are not kept.
        hub.spawn(&default_command(), Some(&a)).unwrap();
        hub.add_dormant(&a, None);
        let saved: Value = serde_json::from_str(&hub.saved()).unwrap();
        let list = saved["sessions"].as_array().unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["agent"], false);
        assert_eq!(list[1]["agent"], true);
        assert_eq!(list[1]["resume"], "abc-123");

        // An agent that said goodbye is a plain shell again; a closed terminal is forgotten.
        with_agent.hook(r#"{"hook_event_name":"SessionEnd"}"#);
        assert_eq!(with_agent.saved().unwrap().resume, None);
        assert!(!with_agent.saved().unwrap().agent);
        hub.close(&shell);
        wait_for("the shell ended", || shell.exited());
        assert_eq!(shell.saved(), None);

        // Next run: one folder is gone meanwhile, the other two get their terminals.
        lost.kill();
        wait_for("the folder went away", || {
            std::fs::remove_dir_all(&gone).is_ok()
        });
        let next = Hub::new(Clock::real(), || {});
        next.set_agent_program(None);
        assert_eq!(next.restore(&saved.to_string()), 2);
        let dirs: Vec<PathBuf> = next.list().iter().filter_map(|s| s.dir()).collect();
        assert_eq!(dirs, [a, b]);
        // Claude Code is not here, so the agent's folder got a shell; its conversation
        // is still remembered for a start where it is.
        assert_eq!(
            next.list()[1].saved().unwrap().resume.as_deref(),
            Some("abc-123")
        );
        assert_eq!(next.restore("not json"), 0);
        for s in hub.list().iter().chain(next.list().iter()) {
            s.kill();
        }
    }

    #[test]
    fn a_quit_asked_from_outside_saves_what_ended_just_before_unless_the_user_closed_it() {
        // At a shutdown the agents are often asked to end before remora (#180).
        let hub = Hub::new(Clock::real(), || {});
        let shells: Vec<Arc<Session>> = (0..4).map(|_| hub.spawn(&[], None).unwrap()).collect();
        let count = |text: String| {
            serde_json::from_str::<Value>(&text).unwrap()["sessions"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(count(hub.saved()), 4);
        // Ended from outside without anyone looking: stays on the board and in the list,
        // however long ago (#189).
        let procs = hooks::processes_born();
        shells[1].end_tree(&procs);
        // Ended in front of the user just after they typed: leaves the board and the list.
        shells[2].set_watched(9, true);
        shells[2].write(b" ");
        shells[2].end_tree(&procs);
        // The user closes it.
        shells[3].kill();
        wait_for("the three ended", || shells[1..].iter().all(|s| s.exited()));
        hub.reap();
        assert_eq!(hub.list().len(), 2);
        assert_eq!(count(hub.saved()), 2);
        assert_eq!(count(hub.saved_counting(RECENTLY_ENDED)), 3);
        // Not what left the board longer ago; what stands on it, still.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(count(hub.saved_counting(Duration::from_millis(250))), 2);
        hub.end_terminals(|| Duration::ZERO, || SETTLE, |_, _| {});
    }

    #[test]
    fn a_number_is_one_terminals_and_the_same_again_takes_it_back() {
        let hub = Hub::new(Clock::fixed(), || {});
        let (a, b) = (hub.add_scripted("a", 80, 24), hub.add_scripted("b", 80, 24));
        assert_eq!(hub.give_number(a.id, 3), Ok(Numbered::Given { from: None }));
        // Given to another, it moves, and says from which.
        let moved = hub.give_number(b.id, 3);
        assert_eq!(moved, Ok(Numbered::Given { from: Some(a.id) }));
        assert_eq!((a.number(), b.number()), (None, Some(3)));
        assert_eq!(hub.give_number(b.id, 3), Ok(Numbered::Taken));
        assert_eq!(b.number(), None);
        // 0 is a number like any other; one terminal has one number at most.
        hub.give_number(a.id, 0).unwrap();
        hub.give_number(a.id, 5).unwrap();
        assert_eq!(a.number(), Some(5));
        assert!(hub.give_number(a.id, 10).is_err());
        assert!(hub.give_number(999, 4).is_err());
        // A worktree nobody is in takes none.
        let bare = hub.add_dormant(&std::env::temp_dir(), None);
        assert_eq!(
            hub.give_number(bare.id, 4),
            Err(crate::board::NO_NUMBER_HERE.to_string())
        );
        assert_eq!(bare.number(), None);
    }

    #[test]
    fn a_number_given_again_just_before_a_quit_from_outside_is_saved_once() {
        // A (3) ends by itself, the user gives 3 to B, remora is asked to quit within
        // the 5 s: only B comes back with 3.
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("renumbered");
        let hub = Hub::new(Clock::real(), || {});
        let shells: Vec<Arc<Session>> = ["a", "b", "c"]
            .iter()
            .map(|name| {
                std::fs::create_dir_all(root.join(name)).unwrap();
                hub.spawn(&[], Some(&root.join(name))).unwrap()
            })
            .collect();
        // Each folder with its number, in the order of the folders.
        let numbers = |hub: &Hub| -> Vec<(String, Option<u64>)> {
            let text = hub.saved_counting(RECENTLY_ENDED);
            let list: Value = serde_json::from_str(&text).unwrap();
            let mut out: Vec<(String, Option<u64>)> = list["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| {
                    let dir = PathBuf::from(s["dir"].as_str().unwrap());
                    let name = dir.file_name().unwrap().to_string_lossy().to_string();
                    (name, s["number"].as_u64())
                })
                .collect();
            out.sort();
            out
        };
        let want = |b: Option<u64>| vec![("a".into(), None), ("b".into(), b), ("c".into(), None)];
        let procs = hooks::processes_born();
        let end = |s: &Arc<Session>| {
            // Ended in front of the user just after they typed: it leaves the list.
            s.set_watched(9, true);
            s.write(b" ");
            s.end_tree(&procs);
            wait_for("it ended", || s.exited());
            hub.reap();
        };
        hub.give_number(shells[0].id, 3).unwrap();
        end(&shells[0]);
        hub.give_number(shells[1].id, 3).unwrap();
        assert_eq!(numbers(&hub), want(Some(3)));
        // Both ended: the one that ended later keeps it.
        std::thread::sleep(Duration::from_millis(20));
        end(&shells[1]);
        assert_eq!(hub.list().len(), 1);
        assert_eq!(numbers(&hub), want(Some(3)));
        hub.end_terminals(|| Duration::ZERO, || SETTLE, |_, _| {});
    }

    #[test]
    fn numbers_come_back_with_their_terminals_and_a_damaged_one_is_no_number() {
        let root = std::env::temp_dir().join(crate::test_dir()).join("numbers");
        let dir = |name: &str| root.join(name);
        for name in ["a", "b", "c", "d", "e", "f", "g", "h"] {
            std::fs::create_dir_all(dir(name)).unwrap();
        }
        let saved = json!({ "sessions": [
            { "dir": dir("a"), "agent": false, "number": 0 },
            { "dir": dir("b"), "agent": false, "number": 9 },
            { "dir": dir("c"), "agent": false, "number": 10 },
            { "dir": dir("d"), "agent": false, "number": -1 },
            { "dir": dir("e"), "agent": false, "number": "3" },
            // Checked before narrowing: not 3.
            { "dir": dir("f"), "agent": false, "number": 259 },
            // Its folder is gone: it is skipped and leaves its number to the next.
            { "dir": dir("gone"), "agent": false, "number": 5 },
            { "dir": dir("g"), "agent": false, "number": 5 },
            // A second 0 from a damaged file: the first one keeps it.
            { "dir": dir("h"), "agent": false, "number": 0 },
        ]});
        let numbers = |hub: &Hub| -> Vec<(String, Option<u8>)> {
            let name = |s: &Session| {
                s.dir()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            };
            hub.list().iter().map(|s| (name(s), s.number())).collect()
        };
        let want: Vec<(String, Option<u8>)> = [
            ("a", Some(0)),
            ("b", Some(9)),
            ("c", None),
            ("d", None),
            ("e", None),
            ("f", None),
            ("g", Some(5)),
            ("h", None),
        ]
        .map(|(n, d)| (n.to_string(), d))
        .to_vec();
        let hub = Hub::new(Clock::real(), || {});
        assert_eq!(hub.restore_with(&saved.to_string(), |_| None), 8);
        assert_eq!(numbers(&hub), want);
        // Written as a plain number, and left out where there is none.
        let text = hub.saved();
        let list: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(list["sessions"][0]["number"], json!(0), "{text}");
        assert_eq!(list["sessions"][1]["number"], json!(9), "{text}");
        assert!(list["sessions"][2].get("number").is_none(), "{text}");
        // Round trip: the same numbers again.
        let next = Hub::new(Clock::real(), || {});
        assert_eq!(next.restore_with(&text, |_| None), 8);
        assert_eq!(numbers(&next), want);
        for s in hub.list().into_iter().chain(next.list()) {
            s.kill();
        }
    }

    #[test]
    fn an_agent_keeps_its_number_whichever_way_it_comes_back() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("agent-numbers");
        let (one, two, three) = (root.join("one"), root.join("two"), root.join("three"));
        for d in [&one, &two, &three] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Resumed, and a shell because the conversation runs outside remora.
        let saved = json!({ "sessions": [
            { "dir": one, "agent": true, "resume": "r-1", "number": 1 },
            { "dir": two, "agent": true, "resume": "held-2", "number": 2 },
        ]});
        let hub = Hub::with_hooks(Clock::real(), || {});
        hub.set_agent_program(Some(lasting_agent()));
        let holder = |id: &str| (id == "held-2").then_some(4242);
        assert_eq!(hub.restore_with(&saved.to_string(), holder), 2);
        let list = hub.list();
        let at = |d: &Path| list.iter().find(|s| s.dir().as_deref() == Some(d)).unwrap();
        assert!(at(&one).command.join(" ").ends_with("--resume r-1"));
        assert_eq!(at(&one).number(), Some(1));
        assert_eq!(at(&two).outside(), Some(4242));
        assert_eq!(at(&two).number(), Some(2));
        // A shell because Claude Code is missing here.
        let next = Hub::with_hooks(Clock::real(), || {});
        next.set_agent_program(None);
        let saved = json!({ "sessions": [
            { "dir": three, "agent": true, "resume": "r-3", "number": 3 },
        ]});
        assert_eq!(next.restore_with(&saved.to_string(), |_| None), 1);
        let shell = next.list().remove(0);
        assert!(!shell.command.iter().any(|a| a == "r-3"));
        assert_eq!(shell.number(), Some(3));
        for s in hub.list().into_iter().chain(next.list()) {
            s.kill();
        }
        hub.cleanup();
        next.cleanup();
    }

    #[test]
    fn what_ended_by_itself_comes_back_until_closed_with_the_conversation_it_ended_with() {
        // #189: a logout ends the shells at once, an agent seconds later; remora ends last.
        let hub = Hub::new(Clock::real(), || {});
        let dir = std::env::temp_dir();
        let event =
            |name: &str, id: &str| json!({"hook_event_name": name, "session_id": id}).to_string();
        let sessions = |hub: &Hub| -> Vec<Value> {
            let list: Value = serde_json::from_str(&hub.saved()).unwrap();
            list["sessions"].as_array().unwrap().clone()
        };
        let procs = hooks::processes_born();
        // An agent whose conversation ended just before its program did, in front of the
        // user who did not type: it stays, and comes back with that conversation.
        let agent = hub.spawn(&[], Some(&dir)).unwrap();
        agent.set_watched(9, true);
        agent.hook(&event("SessionStart", "kept-1"));
        agent.hook(&event("SessionEnd", "kept-1"));
        agent.end_tree(&procs);
        // A shell ended from outside, nobody looking.
        let shell = hub.spawn(&[], Some(&dir)).unwrap();
        shell.end_tree(&procs);
        wait_for("both ended", || agent.exited() && shell.exited());
        hub.reap();
        assert_eq!(hub.list().len(), 2);
        // Long after, as `persist` writes it: both, the agent with its conversation.
        std::thread::sleep(Duration::from_millis(300));
        let list = sessions(&hub);
        assert_eq!(list.len(), 2, "{list:?}");
        assert_eq!(list[0]["resume"], "kept-1", "{list:?}");
        // Closed by the user: gone from both.
        shell.kill();
        hub.reap();
        assert_eq!(sessions(&hub).len(), 1);
        agent.kill();
        hub.reap();
        assert!(sessions(&hub).is_empty());
        hub.cleanup();
    }

    #[test]
    fn a_conversation_is_saved_once_where_it_runs_else_where_it_ended_last() {
        // #189: terminals that ended stay in the list, so two may hold one conversation.
        let hub = Hub::new(Clock::real(), || {});
        let dir = std::env::temp_dir();
        let start = json!({"hook_event_name": "SessionStart", "session_id": "twice-1"}).to_string();
        let procs = hooks::processes_born();
        let older = hub.spawn(&[], Some(&dir)).unwrap();
        let newer = hub.spawn(&[], Some(&dir)).unwrap();
        let resumes = |hub: &Hub| -> Vec<Value> {
            let list: Value = serde_json::from_str(&hub.saved()).unwrap();
            list["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["resume"].clone())
                .collect()
        };
        older.hook(&start);
        older.end_tree(&procs);
        wait_for("the older ended", || older.exited());
        std::thread::sleep(Duration::from_millis(20));
        newer.hook(&start);
        // It runs in the newer: there it comes back, the older comes back without it.
        assert_eq!(resumes(&hub), [Value::Null, json!("twice-1")]);
        // Both ended: the one that ended later keeps it.
        newer.end_tree(&procs);
        wait_for("the newer ended", || newer.exited());
        assert_eq!(resumes(&hub), [Value::Null, json!("twice-1")]);
        // One that runs it again takes it, also from one that ended later.
        let third = hub.spawn(&[], Some(&dir)).unwrap();
        third.hook(&start);
        assert_eq!(resumes(&hub), [Value::Null, Value::Null, json!("twice-1")]);
        for s in hub.list() {
            s.kill();
        }
        hub.cleanup();
    }

    #[test]
    fn a_conversation_moved_to_another_terminal_just_before_a_quit_is_saved_once() {
        // Left in one terminal, resumed in another, then Ctrl+C within the 5 s (#180).
        let hub = Hub::new(Clock::real(), || {});
        let dir = std::env::temp_dir();
        let event =
            |name: &str| json!({"hook_event_name": name, "session_id": "moved-1"}).to_string();
        let first = hub.spawn(&[], Some(&dir)).unwrap();
        let other = hub.spawn(&[], Some(&dir)).unwrap();
        let then = hub.spawn(&[], Some(&dir)).unwrap();
        first.hook(&event("SessionStart"));
        first.hook(&event("SessionEnd"));
        then.hook(&event("SessionStart"));
        let text = hub.saved_counting(RECENTLY_ENDED);
        assert_eq!(text.matches("moved-1").count(), 1, "{text}");
        let list: Value = serde_json::from_str(&text).unwrap();
        let list = list["sessions"].as_array().unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["agent"], false, "{text}");
        assert_eq!(list[2]["resume"], "moved-1", "{text}");
        // Not moved: it still comes back where it ended.
        then.hook(&json!({"hook_event_name": "SessionStart", "session_id": "new-1"}).to_string());
        let text = hub.saved_counting(RECENTLY_ENDED);
        assert_eq!(text.matches("moved-1").count(), 1, "{text}");
        assert!(text.contains("new-1"), "{text}");
        for s in [first, other, then] {
            s.kill();
        }
        hub.cleanup();
    }

    #[test]
    fn remora_that_ends_by_itself_writes_what_stands_on_the_board() {
        // `serve` ends once every program ended, at a logout too: nothing is lost (#180,
        // #189), and a terminal the user closed just before does not come back.
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("save-at-end");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sessions.json");
        let hub = Hub::new(Clock::real(), || {});
        let shell = hub.spawn(&[], None).unwrap();
        *hub.save_file.lock().unwrap() = Some(file.clone());
        let before = hub.saved();
        std::fs::write(&file, &before).unwrap();
        let closed = hub.spawn(&[], None).unwrap();
        // As `persist` last wrote it: both.
        std::fs::write(&file, hub.saved()).unwrap();
        let procs = hooks::processes_born();
        shell.end_tree(&procs);
        closed.kill();
        wait_for("both ended", || shell.exited() && closed.exited());
        hub.reap();
        hub.save_at_end(Ending::ByItself);
        assert!(hub.frozen.load(Ordering::Relaxed));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        // Asked to quit or to restart, the list is written: the shell that ended from
        // outside is still on the board, so it comes back (#189).
        hub.save_at_end(Ending::Asked);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        std::fs::remove_file(&file).unwrap();
        hub.save_at_end(Ending::Restart);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    }

    #[test]
    fn a_run_without_a_list_hands_its_terminals_over_at_a_restart_only() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hand-over");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("handover.json");
        let hub = Hub::new(Clock::real(), || {});
        let shell = hub.spawn(&[], None).unwrap();
        hub.hand_over_to(file.clone());
        assert!(hub.hands_over());
        // Quitting writes no handover: nobody would pick it up.
        hub.save_at_end(Ending::Asked);
        assert!(!file.exists());
        // Written when the restart is decided, and again as remora ends.
        hub.request_restart(false);
        assert!(hub.decide_restart());
        let count = |text: &str| text.matches("\"dir\"").count();
        assert_eq!(count(&std::fs::read_to_string(&file).unwrap()), 1);
        std::fs::remove_file(&file).unwrap();
        hub.save_at_end(Ending::Restart);
        assert_eq!(count(&std::fs::read_to_string(&file).unwrap()), 1);
        // A run with a saved list writes that, never a handover.
        *hub.save_file.lock().unwrap() = Some(dir.join("sessions.json"));
        assert!(!hub.hands_over());
        shell.kill();
        hub.cleanup();
    }

    #[test]
    fn a_restart_whose_list_cannot_be_written_is_taken_back_and_remora_goes_on() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hand-over-fails");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A file where the folder should be: nothing can be written below it.
        std::fs::write(dir.join("state"), "").unwrap();
        for saved_list in [false, true] {
            let hub = Arc::new(Hub::new(Clock::real(), || {}));
            let shell = hub.spawn(&[], None).unwrap();
            let bad = dir.join("state").join("list.json");
            match saved_list {
                true => *hub.save_file.lock().unwrap() = Some(bad.clone()),
                false => hub.hand_over_to(bad.clone()),
            }
            assert!(hub.write_list_for_restart().is_err());
            hub.request_restart(false);
            assert!(!hub.decide_restart(), "taken back");
            assert!(!hub.restarting() && !hub.restart_due());
            let note = hub.header_note().unwrap();
            assert!(
                note.starts_with("restart taken back: cannot write"),
                "{note}"
            );
            assert!(note.contains("list.json"), "{note}");
            // Terminals still start, and the list is still written as it changes.
            let more = hub.spawn(&[], None).unwrap();
            assert!(!hub.frozen.load(Ordering::Relaxed));
            // A key clears the note; a restart that can write goes ahead.
            hub.note_input();
            assert_eq!(hub.header_note(), None);
            let good = dir.join(format!("good-{saved_list}.json"));
            match saved_list {
                true => *hub.save_file.lock().unwrap() = Some(good.clone()),
                false => hub.hand_over_to(good.clone()),
            }
            hub.request_restart(false);
            assert!(hub.decide_restart());
            assert!(
                std::fs::read_to_string(&good)
                    .unwrap()
                    .matches("\"dir\"")
                    .count()
                    == 2
            );
            for s in [shell, more] {
                s.kill();
            }
            hub.cleanup();
        }
    }

    #[test]
    fn once_quitting_is_decided_no_terminal_starts() {
        // As for a restart, under the same gate (#180); a scenario's tile is no program.
        let hub = Arc::new(Hub::new(Clock::real(), || {}));
        let before = hub.spawn(&[], None).unwrap();
        hub.decide_quit();
        assert_eq!(hub.spawn(&[], None).err().unwrap(), QUITTING);
        assert_eq!(hub.spawn_agent(None).err().unwrap(), QUITTING);
        assert_eq!(hub.list().len(), 1);
        // What was there is ended as closing its terminal does, and told how many.
        let mut told = 0;
        hub.end_terminals(|| END_WAIT, || SETTLE, |n, _| told = n);
        assert_eq!(told, 1);
        assert!(before.program_ended());
    }

    #[test]
    fn once_a_restart_is_decided_every_terminal_confirmed_is_in_the_list_and_no_more_start() {
        // Several clients start shells while the restart is decided (#174).
        let hub = Arc::new(Hub::new(Clock::real(), || {}));
        hub.request_restart(false);
        let confirmed: Vec<Vec<Arc<Session>>> = std::thread::scope(|scope| {
            let clients: Vec<_> = (0..4)
                .map(|_| {
                    let hub = hub.clone();
                    scope.spawn(move || {
                        let mut got = Vec::new();
                        for _ in 0..6 {
                            match hub.spawn(&[], None) {
                                Ok(s) => got.push(s),
                                Err(e) => assert_eq!(e, RESTARTING),
                            }
                        }
                        got
                    })
                })
                .collect();
            std::thread::sleep(Duration::from_millis(20));
            assert!(hub.decide_restart());
            clients.into_iter().map(|c| c.join().unwrap()).collect()
        });
        // What it saves now has every terminal a client was told of.
        let list = hub.list();
        let confirmed: Vec<_> = confirmed.into_iter().flatten().collect();
        for s in &confirmed {
            assert!(list.iter().any(|l| l.id == s.id), "terminal {} lost", s.id);
        }
        assert_eq!(list.len(), confirmed.len());
        // From now on, nothing starts, wherever it is asked for.
        assert_eq!(hub.spawn(&[], None).err().unwrap(), RESTARTING);
        assert_eq!(hub.spawn_agent(None).err().unwrap(), RESTARTING);
        let new = hub.new_worktree(None, "late", None, None, crate::board::Base::Here);
        assert_eq!(new.err().unwrap(), RESTARTING);
        assert!(hub.decide_restart(), "decided once, it stays decided");
        for s in &confirmed {
            hub.close(s);
        }
    }

    #[test]
    fn a_restart_is_decided_only_once_the_terminals_starting_are_in_the_list() {
        let hub = Arc::new(Hub::new(Clock::real(), || {}));
        hub.request_restart(false);
        // A terminal half started: past the check, not yet in the list.
        let starting = hub.spawn_gate.read().unwrap();
        let deciding = {
            let hub = hub.clone();
            std::thread::spawn(move || hub.decide_restart())
        };
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !deciding.is_finished(),
            "decided before the terminal was in"
        );
        drop(starting);
        assert!(deciding.join().unwrap());
    }

    #[test]
    fn a_restart_that_waits_is_not_decided_and_terminals_still_start() {
        let clock = Clock::fixed();
        let hub = Hub::new(clock.clone(), || {});
        hub.request_restart(true);
        // A key just now: the restart when idle waits for calm.
        hub.note_input();
        assert!(!hub.decide_restart());
        assert!(!hub.restarting());
        let shell = hub.spawn(&[], None).unwrap();
        hub.close(&shell);
    }
    #[test]
    fn a_restart_when_idle_waits_for_the_user_and_warns_first() {
        let hub = Hub::new(Clock::fixed(), || {});
        hub.clock.set(1000);
        hub.request_restart(true);
        // A line of remora's open (here the window's): no restart, however long.
        hub.set_line_open(0, true);
        hub.clock.set(1000 + 10 * RESTART_CALM_MS);
        assert!(!hub.restart_due());
        assert_eq!(hub.restart_note(), None, "no warning either");
        // Sent or cancelled: then the calm time after the last key.
        hub.note_input();
        hub.set_line_open(0, false);
        let closed = hub.clock.now();
        hub.clock.set(closed + RESTART_CALM_MS - 1);
        assert!(!hub.restart_due(), "not calm yet");
        hub.clock.set(closed + RESTART_CALM_MS);
        assert!(!hub.restart_due(), "calm: the warning starts");
        let note = hub.restart_note().unwrap();
        assert!(note.contains("in 10 s: any key waits"), "{note}");
        hub.clock.set(closed + RESTART_CALM_MS + 4_000);
        assert!(hub.restart_note().unwrap().contains("in 6 s"));
        // A key during the warning puts the restart off to the next calm time.
        hub.note_input();
        assert_eq!(hub.restart_note(), None);
        let key = hub.clock.now();
        hub.clock.set(key + RESTART_WARN_MS);
        assert!(!hub.restart_due(), "calm again first");
        hub.clock.set(key + RESTART_CALM_MS);
        assert!(!hub.restart_due(), "then the warning again");
        hub.clock.set(key + RESTART_CALM_MS + RESTART_WARN_MS);
        assert!(hub.restart_due(), "and then the restart");

        // A browser view's line holds it up too, until that view closes it or goes.
        let hub = Hub::new(Clock::fixed(), || {});
        hub.request_restart(true);
        hub.set_line_open(7, true);
        hub.clock.set(RESTART_CALM_MS + RESTART_WARN_MS);
        assert!(!hub.restart_due());
        hub.set_line_open(7, false);
        assert!(!hub.restart_due(), "the warning");
        hub.clock.set(2 * (RESTART_CALM_MS + RESTART_WARN_MS));
        assert!(hub.restart_due());
    }

    #[test]
    fn a_restart_when_idle_waits_for_every_turn_to_end() {
        let hub = Hub::new(Clock::fixed(), || {});
        let busy = hub.add_scripted("busy", 40, 10);
        busy.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        assert!(!hub.restart_due());
        hub.request_restart(true);
        assert!(hub.restart_waiting());
        assert!(!hub.restart_due());
        // Waiting for permission is still the same turn.
        busy.hook(r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#);
        assert!(!hub.restart_due());
        busy.hook(r#"{"hook_event_name":"Stop"}"#);
        assert!(!hub.restart_due(), "first the warning");
        hub.clock.set(RESTART_WARN_MS);
        assert!(hub.restart_due());
        // At once, whoever works.
        busy.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        hub.request_restart(false);
        assert!(hub.restart_due());
    }

    #[test]
    fn a_waiting_update_says_when_background_work_alone_holds_it() {
        let hub = Hub::new(Clock::fixed(), || {});
        let one = hub.add_scripted("one", 40, 10);
        let two = hub.add_scripted("two", 40, 10);
        hub.set_update(Update::Waiting("4f2c9e1".into()));
        let idle = "remora 4f2c9e1 is built: restart when idle";
        assert_eq!(hub.header_note().as_deref(), Some(idle));
        one.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        one.hook(r#"{"hook_event_name":"Stop","background":2}"#);
        assert_eq!(
            hub.header_note().as_deref(),
            Some("remora 4f2c9e1 is built: waits for background work (1 terminal)")
        );
        // An agent in a turn: the update waits for that first, as before.
        two.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        assert_eq!(hub.header_note().as_deref(), Some(idle));
        two.hook(r#"{"hook_event_name":"Stop","background":1}"#);
        let both = "remora 4f2c9e1 is built: waits for background work (2 terminals)";
        assert_eq!(hub.header_note().as_deref(), Some(both));
        assert!(Update::Waiting("4f2c9e1".into()).waits_with(both));
        assert!(!Update::Waiting("4f2c9e1".into()).waits_with("updating remora: building"));
        // Other news is what it was.
        hub.set_update(Update::Ready("4f2c9e1".into()));
        assert_eq!(hub.header_note(), hub.update().note());
    }

    #[test]
    fn a_restart_when_idle_waits_for_background_work() {
        let hub = Hub::new(Clock::fixed(), || {});
        let agent = hub.add_scripted("agent", 40, 10);
        agent.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        agent.hook(r#"{"hook_event_name":"Stop","background":1}"#);
        assert!(hub.in_turn().is_empty() && hub.busy() == 1);
        hub.request_restart(true);
        hub.clock.set(10 * RESTART_WARN_MS);
        assert!(!hub.restart_due());
        assert_eq!(hub.restart_note(), None, "no warning either");
        // The work ended and woke the agent, which has nothing left to wait for.
        agent.hook(r#"{"hook_event_name":"Stop"}"#);
        assert!(!hub.restart_due(), "the warning");
        hub.clock.set(11 * RESTART_WARN_MS);
        assert!(hub.restart_due());
    }

    #[test]
    fn an_update_runs_in_the_background_and_says_how_it_ended() {
        // A checkout with changes not committed: the update stops before pulling.
        let (main, _) = git::tests::repo("hub-update");
        let source = main.parent().unwrap().join("checkout");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&source)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        std::fs::create_dir_all(&source).unwrap();
        git(&["init", "--quiet"]);
        std::fs::write(source.join("a.txt"), "one").unwrap();
        git(&["add", "a.txt"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "one",
        ]);
        std::fs::write(source.join("a.txt"), "changed").unwrap();

        let hub = Hub::new(Clock::real(), || {});
        assert!(hub.start_update().is_err());
        hub.set_update_source(&source);
        hub.start_update().unwrap();
        wait_for("the update ended", || {
            matches!(hub.update(), Update::Failed(_))
        });
        let note = hub.update().note().unwrap();
        assert!(note.starts_with("update failed: "), "{note}");
        assert!(note.contains("not committed"), "{note}");
        assert_eq!(
            std::fs::read_to_string(source.join("a.txt")).unwrap(),
            "changed"
        );
    }

    #[test]
    fn nothing_running_and_nobody_looking_is_done() {
        let hub = Hub::new(Clock::real(), || {});
        // A program that ends by itself; `kill` would count as the user closing it.
        let quick: Vec<String> = if cfg!(windows) {
            ["cmd", "/c", "ping -n 2 127.0.0.1 >nul"]
                .map(String::from)
                .to_vec()
        } else {
            ["sh", "-c", "sleep 1"].map(String::from).to_vec()
        };
        let shell = hub.spawn(&quick, None).unwrap();
        assert!(!hub.done_unwatched());
        wait_for("the program ended", || shell.exited());
        // Ended while nobody looked: its tile stays, so the board is not deserted...
        hub.reap();
        assert!(!hub.deserted());
        // ...but with no view open, nobody could read it.
        assert!(hub.done_unwatched());
        // A browser view is open: the ended tile is there to be read.
        let viewer = hub.new_viewer();
        assert!(!hub.done_unwatched());
        hub.drop_viewer(viewer);
        assert!(hub.done_unwatched());
        // Tiles without a terminal do not keep remora running either.
        hub.add_dormant(&std::env::temp_dir(), None);
        assert!(hub.done_unwatched());
    }

    /// A stand-in for Claude Code that takes any arguments and runs until killed.
    ///
    /// Not the user's shell: bash and zsh refuse `--settings` and end at once, and a
    /// terminal that ended is not written down, so a test would race that end.
    pub(crate) fn lasting_agent() -> Vec<String> {
        let words: &[&str] = if cfg!(windows) {
            &["cmd", "/k", "rem"]
        } else {
            &["sh", "-c", "sleep 600", "agent"]
        };
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn a_conversation_running_outside_remora_is_not_started_a_second_time() {
        let root = std::env::temp_dir().join(crate::test_dir()).join("outside");
        let (held, free) = (root.join("held"), root.join("free"));
        for d in [&held, &free] {
            std::fs::create_dir_all(d).unwrap();
        }
        let saved = json!({ "sessions": [
            { "dir": held, "agent": true, "resume": "held-1", "turn_open": true },
            { "dir": free, "agent": true, "resume": "free-1" },
        ]});
        let hub = Hub::with_hooks(Clock::real(), || {});
        hub.set_agent_program(Some(lasting_agent()));
        let holder = |id: &str| (id == "held-1").then_some(4242);
        assert_eq!(hub.restore_with(&saved.to_string(), holder), 2);
        let list = hub.list();
        let at = |d: &Path| list.iter().find(|s| s.dir().as_deref() == Some(d)).unwrap();
        let (shell, agent) = (at(&held), at(&free));
        // Not started again: a shell that says where it runs, grey, not "interrupted".
        assert!(
            !shell.command.iter().any(|a| a == "held-1"),
            "{:?}",
            shell.command
        );
        assert_eq!(shell.outside(), Some(4242));
        assert_ne!(shell.state(), State::NeedsYou);
        assert_eq!(shell.note(), None);
        // Still written down, so the next start looks again.
        let again = shell.saved().unwrap();
        assert!(again.agent);
        assert_eq!(again.resume.as_deref(), Some("held-1"));
        // The other conversation comes back as before.
        assert!(agent.command.join(" ").ends_with("--resume free-1"));
        assert_eq!(agent.outside(), None);
        // Once that process is gone, the note goes: a pid that runs nothing.
        shell.set_outside(Some(u32::MAX - 7));
        hub.find_agents();
        assert_eq!(shell.outside(), None);
        for s in hub.list() {
            s.kill();
        }
        hub.cleanup();
    }

    #[test]
    fn a_turn_cut_off_by_remora_stopping_comes_back_interrupted() {
        use crate::session::INTERRUPTED;
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("interrupted");
        let _ = std::fs::remove_dir_all(&root);
        let (busy, done) = (root.join("busy"), root.join("done"));
        for dir in [&busy, &done] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let file = root.join("sessions.json");

        // One agent is in the middle of a turn, the other finished its turn.
        let hub = Hub::with_hooks(Clock::real(), || {});
        hub.set_agent_program(Some(lasting_agent()));
        let working = hub.spawn_agent_resuming(Some(&busy), None, None).unwrap();
        working.hook(r#"{"hook_event_name":"UserPromptSubmit","session_id":"turn-1"}"#);
        let idle = hub.spawn_agent_resuming(Some(&done), None, None).unwrap();
        idle.hook(r#"{"hook_event_name":"UserPromptSubmit","session_id":"turn-2"}"#);
        idle.hook(r#"{"hook_event_name":"Stop"}"#);
        hub.persist(file.clone());
        wait_for("the running turn was written down", || {
            std::fs::read_to_string(&file).is_ok_and(|t| t.contains("turn-1"))
        });

        // remora is killed: no freeze, no goodbye. Its terminals go with it.
        let text = std::fs::read_to_string(&file).unwrap();
        for s in hub.list() {
            s.kill();
        }
        drop(hub);

        let next = Hub::with_hooks(Clock::real(), || {});
        next.set_agent_program(Some(lasting_agent()));
        assert_eq!(next.restore(&text), 2);
        let (cut, calm) = (next.list()[0].clone(), next.list()[1].clone());
        assert_eq!(cut.state(), State::NeedsYou);
        assert_eq!(cut.note().as_deref(), Some(INTERRUPTED));
        assert_eq!(calm.state(), State::Idle);
        // Looking at it does not finish the turn.
        cut.set_watched(1, true);
        assert_eq!(cut.state(), State::NeedsYou);
        // Stopped again before anyone went on: still interrupted next time.
        assert!(cut.saved().unwrap().turn_open);
        assert!(!calm.saved().unwrap().turn_open);
        // Claude Code starting up again says nothing about the turn.
        cut.hook(r#"{"hook_event_name":"SessionStart","session_id":"turn-1"}"#);
        assert_eq!(cut.state(), State::NeedsYou);
        // The user goes on: a new turn, the mark is gone.
        cut.hook(r#"{"hook_event_name":"UserPromptSubmit","session_id":"turn-1"}"#);
        assert_eq!(cut.state(), State::Working);
        assert_eq!(cut.note(), None);
        for s in next.list() {
            s.kill();
        }
        next.cleanup();
    }

    #[test]
    fn an_agent_is_started_with_its_conversation() {
        // A stand-in for Claude Code that stays, to see how it was called.
        let hub = Hub::with_hooks(Clock::real(), || {});
        hub.set_agent_program(Some(lasting_agent()));
        let session = hub
            .spawn_agent_resuming(None, Some("abc-123"), Some("haiku"))
            .unwrap();
        let command = session.command.join(" ");
        assert!(command.contains("--settings"), "{command}");
        assert!(
            command.ends_with("--model haiku --resume abc-123"),
            "{command}"
        );
        // Written down with its model, so it comes back with it.
        let saved = session.saved().unwrap();
        assert!(saved.agent);
        assert_eq!(saved.model.as_deref(), Some("haiku"));
        assert!(
            hub.saved().contains(r#""model":"haiku""#),
            "{}",
            hub.saved()
        );
        session.kill();
        hub.cleanup();
    }

    #[test]
    fn a_new_worktree_gets_its_branch_its_folder_and_its_first_prompt() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("new-worktree");
        // Shells of an earlier run may still hold the folders for a moment.
        wait_for("the old folders went away", || {
            !root.exists() || std::fs::remove_dir_all(&root).is_ok()
        });
        let main = root.join("shop");
        std::fs::create_dir_all(&main).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&main)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "start"]);

        let hub = Hub::with_hooks(Clock::real(), || {});
        // A stand-in for Claude Code that stays, to see how it is called.
        hub.set_agent_program(Some(lasting_agent()));
        let first = hub.spawn(&[], Some(&main)).unwrap();

        // Off the main worktree, with a prompt: an agent in a worktree of its own.
        let prompt = "fix the token refresh";
        let auth = hub
            .new_worktree(
                Some(&main),
                "feat/auth",
                Some(prompt),
                Some("sonnet"),
                Base::Here,
            )
            .unwrap();
        let auth_dir = root.join("shop-wt").join("feat-auth");
        assert!(git::same_dir(&auth.dir().unwrap(), &auth_dir));
        assert_eq!(git::branch_of(&auth_dir).as_deref(), Some("feat/auth"));
        assert_eq!(auth.command.last().map(String::as_str), Some(prompt));
        let command = auth.command.join(" ");
        assert!(command.contains("--model sonnet"), "{command}");
        // Under the main worktree it was made off.
        assert_eq!(auth.group().depth, 1);

        // Off that worktree, without a prompt: a shell in a worktree under it.
        let sub = hub
            .new_worktree(Some(&auth_dir), "feat/auth-tests", None, None, Base::Here)
            .unwrap();
        assert_eq!(sub.group().name, "feat-auth-tests");
        assert_eq!(sub.group().depth, 2);
        assert!(sub.command.iter().all(|arg| arg != prompt));
        let names: Vec<String> = hub.list().iter().map(|s| s.group().name).collect();
        assert_eq!(names, ["shop", "feat-auth", "feat-auth-tests"]);
        // Made here: remora's own, so its tile stays once its terminal is gone.
        assert!(hub.is_own(&auth_dir) && hub.is_own(&sub.dir().unwrap()));

        // However the folder is written, a terminal there stands with the others.
        let dotted = main.join("..").join("shop-wt").join("feat-auth");
        let beside = hub.spawn(&[], Some(&dotted)).unwrap();
        assert_eq!(beside.group().key, auth.group().key);
        let order: Vec<u32> = hub.list().iter().map(|s| s.id).collect();
        assert_eq!(order, [first.id, auth.id, beside.id, sub.id]);

        // With the cursor deep down, off the main worktree: from main's commit, under it.
        let rev = |dir: &Path| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        std::process::Command::new("git")
            .arg("-C")
            .arg(&auth_dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["commit", "-q", "--allow-empty", "-m", "auth work"])
            .output()
            .unwrap();
        let off_main = hub
            .new_worktree(
                Some(&sub.dir().unwrap()),
                "fix/main",
                None,
                None,
                Base::Main,
            )
            .unwrap();
        assert_eq!(off_main.group().depth, 1, "under the main worktree");
        assert_eq!(rev(&off_main.dir().unwrap()), rev(&main));
        assert_ne!(rev(&off_main.dir().unwrap()), rev(&auth_dir));

        // Off origin: refused while there is none; else fetched first, so it holds what
        // origin has now, not what was fetched before.
        let none = hub
            .new_worktree(Some(&auth_dir), "fix/up", None, None, Base::Origin)
            .err()
            .unwrap();
        assert!(none.contains("origin"), "{none}");
        let upstream = root.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        let up = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&upstream)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        up(&["init", "-q", "-b", "main"]);
        up(&["commit", "-q", "--allow-empty", "-m", "theirs"]);
        git(&["remote", "add", "origin", upstream.to_str().unwrap()]);
        git(&["fetch", "-q", "origin"]);
        up(&["commit", "-q", "--allow-empty", "-m", "newer"]);
        let off_origin = hub
            .new_worktree(Some(&auth_dir), "fix/up", None, None, Base::Origin)
            .unwrap();
        assert_eq!(rev(&off_origin.dir().unwrap()), rev(&upstream));
        assert_eq!(off_origin.group().depth, 1, "under the main worktree");

        // What cannot be: a name git would misread, a branch that exists, no repository.
        assert!(hub
            .new_worktree(Some(&main), "--force", None, None, Base::Here)
            .is_err());
        assert!(hub
            .new_worktree(Some(&main), "two words", None, None, Base::Here)
            .is_err());
        let again = hub
            .new_worktree(Some(&main), "feat/auth", None, None, Base::Here)
            .err()
            .unwrap();
        assert!(again.contains("already"), "{again}");
        assert!(hub
            .new_worktree(Some(&std::env::temp_dir()), "x", None, None, Base::Here)
            .is_err());

        for s in [first, auth, sub, beside, off_main, off_origin] {
            s.kill();
        }
        hub.cleanup();
    }
    /// A repository whose checkouts wait until the file it gives exists.
    fn held_checkouts(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(crate::test_dir()).join(name);
        wait_for("the old folders went away", || {
            !root.exists() || std::fs::remove_dir_all(&root).is_ok()
        });
        let main = root.join("shop");
        std::fs::create_dir_all(&main).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&main)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "start"]);
        let hooks = root.join("hooks");
        let go = root.join("go");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("post-checkout");
        let wait = format!(
            "#!/bin/sh\nwhile [ ! -f '{}' ]; do sleep 0.05; done\n",
            go.display()
        );
        std::fs::write(&hook, wait).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        (main, go)
    }

    #[test]
    fn a_restart_waits_for_a_worktree_being_made_and_its_terminal() {
        // Asked for while git makes a worktree: the restart is decided only once its
        // terminal, with the prompt handed over, is in the list (#179).
        let (main, go) = held_checkouts("restart-waits-making");
        // However the test ends, git is let go.
        struct Go(PathBuf);
        impl Drop for Go {
            fn drop(&mut self) {
                let _ = std::fs::write(&self.0, "");
            }
        }
        let _go = Go(go.clone());
        let hub = Hub::with_hooks(Clock::real(), || {});
        hub.set_agent_program(Some(lasting_agent()));
        let first = hub.spawn(&[], Some(&main)).unwrap();
        let prompt = "count searches without results";
        let tile = hub
            .start_worktree(Some(&main), "feat/held", Some(prompt), None, Base::Here)
            .unwrap();
        hub.request_restart(false);
        assert!(!hub.decide_restart());
        let note = hub.header_note().unwrap_or_default();
        assert!(
            note.starts_with("restart waits for the worktree ") && note.contains("feat-held"),
            "{note}"
        );
        std::fs::write(&go, "").unwrap();
        wait_for("the restart is decided", || hub.decide_restart());
        let made = hub
            .list()
            .into_iter()
            .find(|s| !s.dormant && s.start_dir == tile.start_dir)
            .expect("its terminal is in the list");
        assert_eq!(made.command.last().map(String::as_str), Some(prompt));
        for s in [first, made] {
            s.kill();
        }
        hub.cleanup();
    }

    #[test]
    fn quitting_does_not_wait_for_a_worktree_being_made_as_a_restart_does() {
        // The same worktree being made: a restart waits for it (#179), quitting does not,
        // and its terminal does not start after all (#180).
        let (main, go) = held_checkouts("quit-not-waits-making");
        struct Go(PathBuf);
        impl Drop for Go {
            fn drop(&mut self) {
                let _ = std::fs::write(&self.0, "");
            }
        }
        let _go = Go(go.clone());
        let hub = Hub::with_hooks(Clock::real(), || {});
        hub.set_agent_program(Some(lasting_agent()));
        let tile = hub
            .start_worktree(Some(&main), "feat/held", None, None, Base::Here)
            .unwrap();
        hub.request_restart(false);
        assert!(!hub.decide_restart(), "the restart did not wait");
        assert!(hub.worktree_starting().is_some());
        let asked = std::time::Instant::now();
        hub.decide_quit();
        assert!(asked.elapsed() < Duration::from_secs(2), "quitting waited");
        assert!(hub.worktree_starting().is_some(), "git is still at work");
        std::fs::write(&go, "").unwrap();
        wait_for("git is done", || hub.worktree_starting().is_none());
        assert!(
            !hub.list()
                .iter()
                .any(|s| !s.dormant && s.start_dir == tile.start_dir),
            "its terminal started while quitting"
        );
        hub.end_terminals(|| Duration::ZERO, || SETTLE, |_, _| {});
        hub.cleanup();
    }

    #[test]
    fn a_restart_waits_for_a_worktree_being_made_only_so_long() {
        // A fetch or a checkout that hangs holds a restart up to its limit, no longer.
        let clock = Clock::fixed();
        let hub = Hub::with_hooks(clock.clone(), || {});
        let dir = PathBuf::from("shop-wt").join("feat-hung");
        hub.starting.lock().unwrap().push((dir, 0));
        hub.request_restart(false);
        clock.set(RESTART_MAKE_WAIT_MS - 1);
        assert!(!hub.restart_due());
        let note = hub.header_note().unwrap_or_default();
        assert!(note.contains("119 s so far, at most 120 s"), "{note}");
        clock.set(RESTART_MAKE_WAIT_MS);
        assert!(hub.restart_due());
        assert!(hub.decide_restart());
    }

    #[test]
    fn a_new_worktree_from_the_window_gets_its_tile_before_git_is_done() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("start-worktree");
        wait_for("the old folders went away", || {
            !root.exists() || std::fs::remove_dir_all(&root).is_ok()
        });
        let main = root.join("shop");
        std::fs::create_dir_all(&main).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&main)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "start"]);
        // A checkout that takes as long as the test wants: it waits for a file.
        let hooks = root.join("hooks");
        let go = root.join("go");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("post-checkout");
        let wait = format!(
            "#!/bin/sh\nwhile [ ! -f '{}' ]; do sleep 0.05; done\n",
            go.display()
        );
        std::fs::write(&hook, wait).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);

        let hub = Hub::with_hooks(Clock::real(), || {});
        let first = hub.spawn(&[], Some(&main)).unwrap();
        let tile = hub
            .start_worktree(Some(&main), "feat/slow", None, None, Base::Here)
            .unwrap();
        let dir = root.join("shop-wt").join("feat-slow");
        let text = |s: &Session| s.with_screen(|screen| screen.contents());

        // Back at once, while git still checks out: a tile that says so.
        assert!(tile.dormant && !go.exists());
        assert!(
            text(&tile).contains("making the worktree"),
            "{}",
            text(&tile)
        );
        assert_eq!(tile.group().depth, 1, "under the worktree it comes off");
        // Alive, in a step, for the heading (#112).
        let (step, _) = tile.making().unwrap();
        assert_eq!(step, STEP_MAKE);
        // The watcher keeps it, though git does not list it yet; nobody starts there.
        hub.sync_worktrees();
        assert!(hub.get(tile.id).is_some());
        let early = hub.wake_dormant(tile.id, false).err().unwrap();
        assert!(early.contains("yet"), "{early}");
        let twice = hub
            .start_worktree(Some(&main), "feat/slow", None, None, Base::Here)
            .err()
            .unwrap();
        assert!(twice.contains("already"), "{twice}");
        // A second one, closed while git still runs: no terminal starts there later.
        let closed = hub
            .start_worktree(Some(&main), "feat/closed", None, None, Base::Here)
            .unwrap();
        hub.close(&closed);

        // Git is done: a terminal in the new worktree, in the tile's place.
        std::fs::write(&go, "").unwrap();
        wait_for("the terminal took the tile's place", || {
            hub.list().get(1).is_some_and(|s| !s.dormant)
        });
        let made = hub.list()[1].clone();
        assert!(git::same_dir(&made.dir().unwrap(), &dir));
        // What `ctl worktree` waits for: that terminal; the tile says nothing is made.
        let waited = hub.await_worktree(&dir, Duration::from_secs(5)).unwrap();
        assert_eq!(waited.id, made.id);
        assert_eq!(tile.making(), None);
        let gone = root.join("shop-wt").join("feat-closed");
        wait_for("git made the closed one too", || {
            gone.join(".git").is_file()
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            !hub.list()
                .iter()
                .any(|s| !s.dormant && s.dir().is_some_and(|d| git::same_dir(&d, &gone))),
            "a terminal started in a worktree the user closed"
        );
        assert_eq!(git::branch_of(&dir).as_deref(), Some("feat/slow"));

        // What git refuses (a branch that is there) shows in the tile, which stays until
        // it is closed.
        let refused = hub
            .start_worktree(Some(&main), "main", None, None, Base::Here)
            .unwrap();
        wait_for("the tile says why", || {
            text(&refused).contains("could not make it")
        });
        assert_eq!(refused.making(), None, "no longer alive: it failed");
        let why = hub
            .await_worktree(&refused.start_dir.clone().unwrap(), Duration::from_secs(5))
            .err()
            .unwrap();
        assert!(why.contains("could not make it"), "{why}");
        hub.sync_worktrees();
        assert!(hub.get(refused.id).is_some_and(|s| !s.exited()));
        // Known as one that could not be made, for the removal plan, while its tile stays.
        let unmade = refused.start_dir.clone().unwrap();
        assert_eq!(*hub.unmade.lock().unwrap(), [unmade]);
        hub.close(&refused);
        assert!(hub.making.lock().unwrap().is_empty());
        assert!(hub.unmade.lock().unwrap().is_empty());

        for s in [first, made] {
            s.kill();
        }
        hub.cleanup();
    }

    #[test]
    fn a_team_programs_review_reaches_the_badge_of_each_terminal_in_its_worktree() {
        let dir = std::env::temp_dir().join(format!("remora-review-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let hub = Hub::new(Clock::real(), || {});
        let shell = hub.spawn(&[], Some(&dir)).unwrap();
        wait_for("its worktree", || shell.worktree().is_some());
        shell.set_pr(git::Pr::from_short(&serde_json::json!({"number": 24,
            "checks": "passing", "thread": "https://chat.example.com/t/24"})));
        let key = group_key(&shell.worktree().unwrap());
        {
            let mut team = hub.team.lock().unwrap();
            team.set_programs(Some(vec![crate::team::Program {
                id: "acme".into(),
                command: vec!["acme".into()],
            }]));
            let reply = serde_json::json!({"protocol": 1, "items": [{"id": "review.acme/shop.24",
                "worktree": key, "kind": "review", "title": "review", "state": "points",
                "changed_at": "2026-12-24T09:48:00Z"}]});
            team.take_items_for(
                "acme",
                crate::team::Reply::Ok(reply),
                &[(key.clone(), Some(24))],
            );
        }
        // Not while the programs are not asked: a scenario's own states stay.
        hub.spread_reviews();
        assert_eq!(
            shell.badge().unwrap().text,
            "#24 checks pass \u{b7} in review"
        );
        hub.team_asked.store(true, Ordering::Relaxed);
        hub.spread_reviews();
        assert_eq!(
            shell.badge().unwrap().text,
            "#24 checks pass \u{b7} review: points open"
        );
        assert_eq!(shell.short_badge().unwrap().text, "#24 review: points open");

        // A look with nothing new spreads nothing: it runs on every wake of the window.
        let stale = git::TeamReview {
            state: git::ReviewState::Done,
            news: false,
        };
        shell.set_review(Some(stale));
        hub.team_look(&key);
        assert!(
            shell.badge().unwrap().text.ends_with("checks pass"),
            "untouched"
        );
        hub.spread_reviews();

        // The worktree switched to another branch: #25 has no review until the program
        // answers for it, only part 1's word.
        shell.set_pr(git::Pr::from_short(&serde_json::json!({"number": 25,
            "checks": "passing", "thread": "https://chat.example.com/t/25"})));
        hub.spread_reviews();
        assert_eq!(
            shell.badge().unwrap().text,
            "#25 checks pass \u{b7} in review"
        );
        shell.kill();
        hub.cleanup();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
