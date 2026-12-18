//! What the user can do, apart from typing into a terminal: move around the overview, zoom
//! in and out, open and close sessions. It knows nothing about windows, so the same commands
//! can come from keys and the mouse, from a test, or from a script that renders images.

use std::sync::Arc;

use crate::hub::Hub;
use crate::session::Session;
use crate::ui::{Mode, Ui};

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
    /// Any key that means nothing here. It still cancels a pending question.
    Other,
    /// Select session number N (from 1) and zoom into it.
    Jump(usize),
    /// A click at a point of the window.
    Click(f32, f32),
}

impl Cmd {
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
            "other" => Cmd::Other,
            _ => {
                if let Some(n) = word.strip_prefix("jump:") {
                    Cmd::Jump(n.parse().map_err(|_| format!("bad command {word}"))?)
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

pub struct Control {
    pub hub: Arc<Hub>,
    pub ui: Ui,
}

impl Control {
    pub fn new(hub: Arc<Hub>, mode: Mode) -> Control {
        Control {
            hub,
            ui: Ui::new(mode, 1.0),
        }
    }

    pub fn selected(&self) -> Option<Arc<Session>> {
        self.hub.list().get(self.ui.cursor).cloned()
    }

    /// Call after the mode, the cursor or the session list changed: keeps the cursor on a
    /// session and tells each session whether the user is looking at it.
    pub fn sync(&mut self) {
        let list = self.hub.list();
        self.ui.cursor = self.ui.cursor.min(list.len().saturating_sub(1));
        for (i, s) in list.iter().enumerate() {
            s.set_watched(self.ui.mode == Mode::Focus && i == self.ui.cursor);
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        let mode = if self.hub.list().is_empty() {
            Mode::Overview
        } else {
            mode
        };
        self.ui.set_mode(mode, self.hub.clock.now());
        self.sync();
    }

    /// Starts the user's shell in a new session and zooms into it.
    pub fn new_session(&mut self) -> Result<(), String> {
        self.hub.spawn(&[])?;
        self.ui.cursor = self.hub.list().len() - 1;
        self.set_mode(Mode::Focus);
        Ok(())
    }

    /// Drops ended sessions. When the one in focus ended, the view goes back to the
    /// overview. Returns true when no session is left.
    pub fn reap(&mut self) -> bool {
        let focused = (self.ui.mode == Mode::Focus)
            .then(|| self.selected().map(|s| s.id))
            .flatten();
        if self.hub.reap() > 0 {
            let list = self.hub.list();
            match focused.and_then(|id| list.iter().position(|s| s.id == id)) {
                Some(i) => self.ui.cursor = i,
                None if focused.is_some() => self.ui.set_mode(Mode::Overview, self.hub.clock.now()),
                None => {}
            }
            self.sync();
        }
        self.hub.list().is_empty()
    }

    /// Carries out one command in a window of `w` x `h` pixels. In focus only `Toggle`
    /// does something: every other key belongs to the terminal.
    pub fn apply(&mut self, cmd: Cmd, w: f32, h: f32) {
        if cmd == Cmd::Toggle {
            let mode = match self.ui.mode {
                Mode::Focus => Mode::Overview,
                Mode::Overview => Mode::Focus,
            };
            self.set_mode(mode);
            return;
        }
        if self.ui.mode == Mode::Focus {
            return;
        }
        let n = self.hub.list().len();
        if self.ui.confirm_close {
            self.ui.confirm_close = false;
            if cmd == Cmd::Yes {
                if let Some(session) = self.selected() {
                    session.kill();
                    // A scripted session is gone at once; a program takes a moment and
                    // reports back through the hub.
                    self.reap();
                }
            }
            return;
        }
        if n == 0 {
            return;
        }
        let cols = self.ui.columns(n, w, h);
        let cursor = self.ui.cursor;
        match cmd {
            Cmd::Left if cursor > 0 => self.ui.cursor = cursor - 1,
            Cmd::Right if cursor + 1 < n => self.ui.cursor = cursor + 1,
            Cmd::Up if cursor >= cols => self.ui.cursor = cursor - cols,
            Cmd::Down if cursor + cols < n => self.ui.cursor = cursor + cols,
            Cmd::Open => self.set_mode(Mode::Focus),
            Cmd::Close => self.ui.confirm_close = true,
            Cmd::Jump(i) if (1..=n).contains(&i) => {
                self.ui.cursor = i - 1;
                self.set_mode(Mode::Focus);
            }
            Cmd::Click(x, y) => {
                if let Some(i) = self.ui.tile_at(n, w, h, x, y) {
                    self.ui.cursor = i;
                    self.set_mode(Mode::Focus);
                }
            }
            _ => {}
        }
        self.sync();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::Scenario;
    use crate::session::{Clock, State};

    const W: f32 = 1280.0;
    const H: f32 = 800.0;

    /// Five scripted sessions: with this window that is three tiles above two.
    fn five() -> (Control, crate::scenario::Player) {
        let text = "session a\n@0 a\nsession b\n@0 b\n@+500x8 .\nsession c\n@0 c\n\
                    session d\n@0 d\nsession e\n@0 e\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        ctl.sync();
        (ctl, player)
    }

    fn run(ctl: &mut Control, words: &str) {
        for word in words.split_whitespace() {
            ctl.apply(Cmd::parse(word).unwrap(), W, H);
        }
    }

    #[test]
    fn arrows_move_inside_the_grid_and_stop_at_its_edges() {
        let (mut ctl, _) = five();
        assert_eq!(ctl.ui.columns(5, W, H), 3);
        run(&mut ctl, "left up");
        assert_eq!(ctl.ui.cursor, 0);
        run(&mut ctl, "right right right");
        assert_eq!(ctl.ui.cursor, 3, "right walks on into the next row");
        run(&mut ctl, "up");
        assert_eq!(ctl.ui.cursor, 0);
        run(&mut ctl, "right right down");
        assert_eq!(ctl.ui.cursor, 2, "no tile below the third one");
        run(&mut ctl, "left down right right");
        assert_eq!(ctl.ui.cursor, 4);
    }

    #[test]
    fn open_and_toggle_switch_between_overview_and_focus() {
        let (mut ctl, _) = five();
        run(&mut ctl, "right open");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 1));
        run(&mut ctl, "left right close");
        assert_eq!(ctl.ui.cursor, 1, "in focus the keys belong to the terminal");
        assert!(!ctl.ui.confirm_close);
        run(&mut ctl, "toggle");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Overview, 1));
        run(&mut ctl, "jump:4");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 3));
        run(&mut ctl, "toggle jump:9");
        assert_eq!(ctl.ui.mode, Mode::Overview, "there is no ninth session");
    }

    #[test]
    fn a_click_opens_the_tile_under_it_and_nothing_else() {
        let (mut ctl, _) = five();
        run(&mut ctl, "click:5,5");
        assert_eq!(
            ctl.ui.mode,
            Mode::Overview,
            "a click beside the tiles does nothing"
        );
        run(&mut ctl, "click:640,300");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 1));
        run(&mut ctl, "toggle click:1100,500");
        assert_eq!(ctl.ui.mode, Mode::Overview, "the sixth place is empty");
        run(&mut ctl, "click:200,540");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 3));
    }

    #[test]
    fn closing_needs_a_yes() {
        let (mut ctl, _) = five();
        run(&mut ctl, "right close");
        assert!(ctl.ui.confirm_close);
        run(&mut ctl, "other");
        assert!(!ctl.ui.confirm_close);
        assert_eq!(ctl.hub.list().len(), 5, "any other key keeps the session");
        run(&mut ctl, "close left");
        assert_eq!(
            (ctl.hub.list().len(), ctl.ui.cursor),
            (5, 1),
            "the key only cancels"
        );
        run(&mut ctl, "close yes");
        let names: Vec<String> = ctl.hub.list().iter().map(|s| s.name.clone()).collect();
        assert_eq!(names, ["a", "c", "d", "e"]);
        assert_eq!(
            ctl.ui.cursor, 1,
            "the cursor stays in place, now on the next session"
        );
    }

    #[test]
    fn closing_the_last_session_leaves_an_empty_overview() {
        let hub = Hub::new(Clock::fixed(), || {});
        Scenario::parse("session only\n@0 x\n").unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Focus);
        ctl.sync();
        run(&mut ctl, "toggle close yes");
        assert!(ctl.hub.list().is_empty());
        run(&mut ctl, "open toggle right close");
        assert_eq!(ctl.ui.mode, Mode::Overview);
        assert!(!ctl.ui.confirm_close);
    }

    #[test]
    fn work_nobody_watched_turns_unseen_and_looking_clears_it() {
        let (mut ctl, mut player) = five();
        let state = |ctl: &Control, i: usize| ctl.hub.list()[i].state();
        player.advance(&ctl.hub, 3000);
        assert_eq!(state(&ctl, 1), State::Working);
        assert_eq!(
            state(&ctl, 0),
            State::Idle,
            "one line of output is not work"
        );
        player.advance(&ctl.hub, 6000);
        assert_eq!(state(&ctl, 1), State::Unseen);
        run(&mut ctl, "right");
        assert_eq!(
            state(&ctl, 1),
            State::Unseen,
            "selecting a tile is not looking"
        );
        run(&mut ctl, "open");
        assert_eq!(state(&ctl, 1), State::Idle);
        run(&mut ctl, "toggle");
        assert_eq!(state(&ctl, 1), State::Idle);
    }

    #[test]
    fn work_that_was_watched_never_turns_unseen() {
        let (mut ctl, mut player) = five();
        run(&mut ctl, "jump:2");
        player.advance(&ctl.hub, 6000);
        assert_eq!(ctl.hub.list()[1].state(), State::Idle);
    }
}
