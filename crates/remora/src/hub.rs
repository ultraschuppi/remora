//! All sessions of the app, in the order the user sees them.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crate::git;
use crate::hooks;
use crate::session::{default_command, Clock, Session};

/// Something only the window can do, asked for from outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    Focus(u32),
    Overview,
    Next,
}

pub struct Hub {
    sessions: Mutex<Vec<Arc<Session>>>,
    pub clock: Arc<Clock>,
    next_id: AtomicU32,
    wake: Arc<dyn Fn() + Send + Sync>,
    grid: Mutex<(u16, u16)>,
    /// Where agent hooks of this run write their events, one file per session.
    hook_dir: Option<PathBuf>,
    next_viewer: AtomicU32,
    /// True once a window shows this hub.
    has_window: AtomicBool,
    /// What the command line asked of the window; the window picks it up when woken.
    requests: Mutex<Vec<Request>>,
    /// The folder remora was started in: its repository's worktrees get tiles.
    home: Option<PathBuf>,
    /// Worktrees the user hid for this run.
    hidden: Mutex<Vec<PathBuf>>,
}

impl Hub {
    /// `wake` runs (on any thread) whenever a session changed.
    pub fn new(clock: Arc<Clock>, wake: impl Fn() + Send + Sync + 'static) -> Arc<Hub> {
        Hub::build(clock, wake, None)
    }

    /// Like `new`, and also listens for agent hook events of the terminals it starts.
    pub fn with_hooks(clock: Arc<Clock>, wake: impl Fn() + Send + Sync + 'static) -> Arc<Hub> {
        let dir = std::env::temp_dir().join(format!("remora-{}", std::process::id()));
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
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || watch_worktrees(weak));
    }

    /// True when no terminal is left: only tiles that offer to start one, or nothing.
    pub fn deserted(&self) -> bool {
        self.list().iter().all(|s| s.dormant)
    }

    fn build(
        clock: Arc<Clock>,
        wake: impl Fn() + Send + Sync + 'static,
        hook_dir: Option<PathBuf>,
    ) -> Arc<Hub> {
        Arc::new(Hub {
            sessions: Mutex::new(Vec::new()),
            clock,
            next_id: AtomicU32::new(1),
            wake: Arc::new(wake),
            grid: Mutex::new((100, 30)),
            hook_dir,
            next_viewer: AtomicU32::new(1),
            has_window: AtomicBool::new(false),
            requests: Mutex::new(Vec::new()),
            home: std::env::current_dir().ok(),
            hidden: Mutex::new(Vec::new()),
        })
    }

    pub fn list(&self) -> Vec<Arc<Session>> {
        self.sessions.lock().unwrap().clone()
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
        let fallback;
        let command = if command.is_empty() {
            fallback = default_command();
            &fallback
        } else {
            command
        };
        // Without a folder it starts where remora did; say so, so the tile knows its place.
        let cwd = cwd.or(self.home.as_deref());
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
        s.refresh();
        self.sessions.lock().unwrap().push(s.clone());
        Ok(s)
    }

    /// Starts Claude Code in a new session, with remora's hooks switched on for just that
    /// run. Claude Code's own settings file is not touched.
    pub fn spawn_agent(&self, cwd: Option<&Path>) -> Result<Arc<Session>, String> {
        let mut command = hooks::find_claude().ok_or("claude was not found on the PATH")?;
        let dir = self.hook_dir.as_ref().ok_or("no folder for hook events")?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let settings = dir.join("claude-settings.json");
        let text = hooks::fragment(&exe.to_string_lossy()).to_string();
        std::fs::write(&settings, text).map_err(|e| format!("{}: {e}", settings.display()))?;
        command.push("--settings".into());
        command.push(settings.to_string_lossy().to_string());
        self.spawn(&command, cwd)
    }

    /// A tile for a worktree with no terminal in it.
    pub fn add_dormant(&self, dir: &Path, shown_branch: Option<&str>) -> Arc<Session> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let s = Session::dormant(id, dir, shown_branch, self.clock.clone());
        self.sessions.lock().unwrap().push(s.clone());
        s
    }

    /// Starts a terminal in the worktree of a dormant tile (Claude Code when `agent`)
    /// and puts it in the tile's place.
    pub fn wake_dormant(&self, id: u32, agent: bool) -> Result<Arc<Session>, String> {
        let tile = self
            .get(id)
            .filter(|s| s.dormant)
            .ok_or("not a dormant tile")?;
        let dir = tile.start_dir.clone();
        let session = if agent {
            self.spawn_agent(dir.as_deref())?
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
        Ok(session)
    }

    /// Closes a session. A dormant tile is only hidden, for this run; its worktree is
    /// not touched.
    pub fn close(&self, session: &Session) {
        if let (true, Some(dir)) = (session.dormant, &session.start_dir) {
            self.hidden.lock().unwrap().push(dir.clone());
        }
        session.kill();
    }

    pub fn add_scripted(&self, name: &str, cols: u16, rows: u16) -> Arc<Session> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let s = Session::scripted(id, name, cols, rows, self.clock.clone());
        self.sessions.lock().unwrap().push(s.clone());
        s
    }

    /// Drops sessions that have ended and have nothing left to show. Returns how many went.
    pub fn reap(&self) -> usize {
        let mut list = self.sessions.lock().unwrap();
        let before = list.len();
        list.retain(|s| !s.gone());
        before - list.len()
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
    pub fn cleanup(&self) {
        if let Some(dir) = &self.hook_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A number for one more viewer of sessions (a browser view).
    pub fn new_viewer(&self) -> u32 {
        self.next_viewer.fetch_add(1, Ordering::Relaxed)
    }

    /// Takes a viewer away from every session, when its view closes.
    pub fn drop_viewer(&self, viewer: u32) {
        for s in self.list() {
            s.set_watched(viewer, false);
        }
    }

    pub fn set_has_window(&self) {
        self.has_window.store(true, Ordering::Relaxed);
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
                changed = true;
            }
            *from += end as u64 + 1;
        }
        if changed {
            hub.wake();
        }
    }
}

/// Keeps the tiles in line with the worktrees on disk, and looks up their pull requests,
/// until the hub is gone.
fn watch_worktrees(hub: Weak<Hub>) {
    let mut looked_up: HashMap<PathBuf, (std::time::Instant, Option<String>)> = HashMap::new();
    loop {
        let Some(hub) = hub.upgrade() else {
            return;
        };
        let changed = hub.sync_worktrees();
        // Pull requests change slowly and asking costs a network call, so not too often.
        // A branch switch asks again at once.
        let mut asked = false;
        for session in hub.list() {
            let Some(dir) = session.worktree() else {
                continue;
            };
            let branch = git::branch_of(&dir);
            let fresh = looked_up
                .get(&dir)
                .is_some_and(|(at, b)| *b == branch && at.elapsed() < Duration::from_secs(90));
            if !fresh {
                looked_up.insert(dir.clone(), (std::time::Instant::now(), branch.clone()));
                // When gh cannot say, the tile says nothing rather than something old.
                let pr = branch.and_then(|_| git::fetch_pr(&dir)).flatten();
                for other in hub.list() {
                    if other.worktree().as_deref() == Some(dir.as_path()) {
                        other.set_pr(pr.clone());
                    }
                }
                asked = true;
            }
        }
        if changed || asked {
            hub.wake();
        }
        drop(hub);
        std::thread::sleep(Duration::from_secs(3));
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
        let live: Vec<PathBuf> = sessions
            .iter()
            .filter(|s| !s.dormant && !s.exited())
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
        let hidden = self.hidden.lock().unwrap().clone();
        let has = |list: &[PathBuf], dir: &Path| list.iter().any(|d| git::same_dir(d, dir));
        let mut changed = false;
        for s in sessions.iter().filter(|s| s.dormant && !s.exited()) {
            let dir = s.start_dir.clone().unwrap_or_default();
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
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::State;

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
    fn worktrees_without_a_terminal_get_a_tile_until_one_starts_there() {
        let (main, linked) = git::tests::repo("hub-worktrees");
        let hub = Hub::new(Clock::real(), || {});
        let dormant = |hub: &Hub| -> Vec<String> {
            let list = hub.list();
            let tiles = list.iter().filter(|s| s.state() == State::Dormant);
            tiles.map(|s| s.name.clone()).collect()
        };
        assert!(hub.sync_worktrees_from(Some(&main.join("src"))));
        assert_eq!(dormant(&hub), ["shop", "shop-fix"]);
        assert_eq!(hub.list()[1].place().as_deref(), Some("feat/fix-auth"));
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
}
