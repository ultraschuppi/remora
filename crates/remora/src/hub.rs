//! All sessions of the app, in the order the user sees them.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crate::session::{default_command, Clock, Session};

pub struct Hub {
    sessions: Mutex<Vec<Arc<Session>>>,
    pub clock: Arc<Clock>,
    next_id: AtomicU32,
    wake: Arc<dyn Fn() + Send + Sync>,
    grid: Mutex<(u16, u16)>,
}

impl Hub {
    /// `wake` runs (on any thread) whenever a session changed.
    pub fn new(clock: Arc<Clock>, wake: impl Fn() + Send + Sync + 'static) -> Arc<Hub> {
        Arc::new(Hub {
            sessions: Mutex::new(Vec::new()),
            clock,
            next_id: AtomicU32::new(1),
            wake: Arc::new(wake),
            grid: Mutex::new((100, 30)),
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

    /// Starts a program (the user's shell when `command` is empty) in a new session.
    pub fn spawn(&self, command: &[String]) -> Result<Arc<Session>, String> {
        let fallback;
        let command = if command.is_empty() {
            fallback = default_command();
            &fallback
        } else {
            command
        };
        let (cols, rows) = *self.grid.lock().unwrap();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let s = Session::spawn(
            id,
            command,
            cols,
            rows,
            self.clock.clone(),
            self.wake.clone(),
        )?;
        self.sessions.lock().unwrap().push(s.clone());
        Ok(s)
    }

    pub fn add_scripted(&self, name: &str, cols: u16, rows: u16) -> Arc<Session> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let s = Session::scripted(id, name, cols, rows, self.clock.clone());
        self.sessions.lock().unwrap().push(s.clone());
        s
    }

    /// Drops sessions whose program has ended. Returns how many went.
    pub fn reap(&self) -> usize {
        let mut list = self.sessions.lock().unwrap();
        let before = list.len();
        list.retain(|s| !s.exited());
        before - list.len()
    }

    /// The grid every pty session gets: what fits the window when a session is in focus.
    pub fn resize_all(&self, cols: u16, rows: u16) {
        *self.grid.lock().unwrap() = (cols, rows);
        for s in self.list() {
            s.resize(cols, rows);
        }
    }

    pub fn wake(&self) {
        (self.wake)();
    }
}
