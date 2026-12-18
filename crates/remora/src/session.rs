//! One terminal session: a program on a pty that this process owns, plus the parsed screen.
//! Viewers (the window, browser tabs) subscribe and get the screen state, then the raw output.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};

pub enum Msg {
    Output(Vec<u8>),
    Size(u16, u16),
    Exited,
}

struct Shared {
    parser: vt100::Parser,
    subs: Vec<Sender<Msg>>,
    exited: bool,
}

pub struct Session {
    shared: Arc<Mutex<Shared>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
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

impl Session {
    /// Starts `command` on a new pty. `wake` runs (on another thread) after every change.
    pub fn spawn(
        command: &[String],
        cols: u16,
        rows: u16,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Arc<Session>, String> {
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(|e| format!("no pty: {e}"))?;
        let mut cmd = CommandBuilder::new(&command[0]);
        cmd.args(&command[1..]);
        if let Ok(dir) = std::env::current_dir() {
            cmd.cwd(dir);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("cannot start {}: {e}", command[0]))?;
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("no pty reader: {e}"))?;
        let writer = Arc::new(Mutex::new(
            pair.master
                .take_writer()
                .map_err(|e| format!("no pty writer: {e}"))?,
        ));
        let shared = Arc::new(Mutex::new(Shared {
            parser: vt100::Parser::new(nz(rows), nz(cols), 5000),
            subs: Vec::new(),
            exited: false,
        }));

        let wake = Arc::new(wake);
        {
            let shared = shared.clone();
            let writer = writer.clone();
            let wake = wake.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 16384];
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    let bytes = &buf[..n];
                    let reply = {
                        let mut s = shared.lock().unwrap();
                        s.parser.process(bytes);
                        s.subs
                            .retain(|tx| tx.send(Msg::Output(bytes.to_vec())).is_ok());
                        queries(bytes, s.parser.screen())
                    };
                    if !reply.is_empty() {
                        let mut w = writer.lock().unwrap();
                        let _ = w.write_all(&reply);
                        let _ = w.flush();
                    }
                    wake();
                }
                finish(&shared);
                wake();
            });
        }
        {
            // On Windows the pty reader does not end when the program does, so watch the
            // program itself too.
            let shared = shared.clone();
            std::thread::spawn(move || {
                let _ = child.wait();
                // Let the reader drain what is left.
                std::thread::sleep(std::time::Duration::from_millis(150));
                finish(&shared);
                wake();
            });
        }

        Ok(Arc::new(Session {
            shared,
            writer,
            master: Mutex::new(pair.master),
        }))
    }

    pub fn write(&self, bytes: &[u8]) {
        let mut w = self.writer.lock().unwrap();
        let _ = w.write_all(bytes);
        let _ = w.flush();
    }

    /// Pastes text, bracketed when the program asked for that.
    pub fn paste(&self, text: &str) {
        let bracketed = self.with_screen(|s| s.bracketed_paste());
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            let clean = text.replace("\x1b[201~", "");
            self.write(format!("\x1b[200~{clean}\x1b[201~").as_bytes());
        } else {
            self.write(text.as_bytes());
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let mut s = self.shared.lock().unwrap();
        let (r, c) = s.parser.screen().size();
        if (r.get(), c.get()) == (rows, cols) {
            return;
        }
        let _ = self.master.lock().unwrap().resize(size(cols, rows));
        s.parser.screen_mut().set_size(nz(rows), nz(cols));
        s.subs.retain(|tx| tx.send(Msg::Size(cols, rows)).is_ok());
    }

    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        f(self.shared.lock().unwrap().parser.screen())
    }

    /// Scrolls the view back by `delta` lines (negative: towards the present).
    pub fn scroll(&self, delta: i32) {
        let mut s = self.shared.lock().unwrap();
        let now = s.parser.screen().scrollback() as i32;
        s.parser
            .screen_mut()
            .set_scrollback((now + delta).max(0) as usize);
    }

    pub fn exited(&self) -> bool {
        self.shared.lock().unwrap().exited
    }

    /// The size, the bytes that rebuild the current screen, and everything after that.
    pub fn subscribe(&self) -> (u16, u16, Vec<u8>, Receiver<Msg>) {
        let mut s = self.shared.lock().unwrap();
        let (tx, rx) = channel();
        let screen = s.parser.screen();
        let (rows, cols) = screen.size();
        let state = screen.state_formatted().into_bytes();
        if s.exited {
            let _ = tx.send(Msg::Exited);
        } else {
            s.subs.push(tx);
        }
        (cols.get(), rows.get(), state, rx)
    }
}

fn finish(shared: &Mutex<Shared>) {
    let mut s = shared.lock().unwrap();
    if !s.exited {
        s.exited = true;
        for tx in s.subs.drain(..) {
            let _ = tx.send(Msg::Exited);
        }
    }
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
