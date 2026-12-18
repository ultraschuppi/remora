//! All sessions of the app, in the order the user sees them.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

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
