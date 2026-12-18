//! The window's side of the commands: `Ui::apply` decides what a command means for the
//! view, and this carries out what it asks of the sessions. It knows nothing about windows,
//! so the same commands can come from keys and the mouse, from a test, or from a script
//! that renders images.

use std::sync::Arc;

pub use crate::board::Cmd;
use crate::board::{Effect, State};
use crate::hub::Hub;
use crate::session::Session;
use crate::ui::{Mode, Ui};

/// The window counts as one viewer of a session; browser views get other numbers.
pub const WINDOW: u32 = 0;

pub struct Control {
    pub hub: Arc<Hub>,
    pub ui: Ui,
    /// Text the user copied, until the window puts it on the clipboard.
    pub copied: Option<String>,
    /// How many terminals waited for the user when `attention` last looked.
    waiting: usize,
}

impl Control {
    pub fn new(hub: Arc<Hub>, mode: Mode) -> Control {
        Control {
            hub,
            ui: Ui::new(mode, 1.0),
            copied: None,
            waiting: 0,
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
            s.set_watched(WINDOW, self.ui.mode == Mode::Focus && i == self.ui.cursor);
        }
    }

    /// What the window should be called now, and whether one more terminal waits for the
    /// user than at the last call: the moment to ask for attention.
    pub fn attention(&mut self) -> (String, bool) {
        let states: Vec<State> = self.hub.list().iter().map(|s| s.state()).collect();
        let waiting = states.iter().filter(|s| **s == State::NeedsYou).count();
        let more = waiting > self.waiting;
        self.waiting = waiting;
        (crate::board::window_title(&states), more)
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.ui
            .go(mode, self.hub.list().len(), self.hub.clock.now());
        self.sync();
    }

    /// Zooms into the session with this id, if it is there.
    pub fn focus(&mut self, id: u32) -> bool {
        match self.hub.list().iter().position(|s| s.id == id) {
            Some(i) => {
                self.ui.cursor = i;
                self.set_mode(Mode::Focus);
                true
            }
            None => false,
        }
    }

    /// Starts a new session and zooms into it: Claude Code when `agent`, else the user's
    /// shell. What went wrong is shown in the overview.
    pub fn new_session(&mut self, agent: bool) {
        let started = if agent {
            self.hub.spawn_agent(None)
        } else {
            self.hub.spawn(&[], None)
        };
        match started {
            Ok(_) => {
                self.ui.cursor = self.hub.list().len() - 1;
                self.set_mode(Mode::Focus);
            }
            Err(e) => self.ui.message = Some(e),
        }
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
        self.hub.deserted()
    }

    /// Carries out one command in a window of `w` x `h` pixels.
    pub fn apply(&mut self, cmd: Cmd, w: f32, h: f32) {
        let list = self.hub.list();
        let states: Vec<_> = list.iter().map(|s| s.state()).collect();
        match self.ui.apply(cmd, &states, w, h, self.hub.clock.now()) {
            Effect::None => {}
            Effect::Start(agent) => self.new_session(agent),
            Effect::Copy(i, span) => {
                let text = list[i].with_screen(|s| crate::board::copy_text(s, span));
                if !text.is_empty() {
                    self.copied = Some(text);
                }
            }
            Effect::Scroll(i, pages) => {
                let (_, rows) = list[i].grid();
                // One line stays in sight, to keep one's place.
                list[i].scroll(pages * (rows as i32 - 1).max(1));
            }
            Effect::StartAt(i, agent) => match self.hub.wake_dormant(list[i].id, agent) {
                Ok(_) => {
                    self.ui.cursor = i;
                    self.set_mode(Mode::Focus);
                }
                Err(e) => self.ui.message = Some(e),
            },
            Effect::Close(i) => {
                self.hub.close(&list[i]);
                // A scripted session is gone at once; a program takes a moment and
                // reports back through the hub.
                self.reap();
            }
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

    /// Four sessions with hook events: a plain one, one that asks for a permission, one
    /// that finishes a turn, one whose program ends.
    fn agents() -> (Control, crate::scenario::Player) {
        let text = r#"
session plain
@0 a
session asks
@0 b
^1000 {"hook_event_name":"UserPromptSubmit","cwd":"/work/shop"}
^+1000 {"hook_event_name":"PreToolUse","tool_name":"Bash"}
^+500 {"hook_event_name":"Notification","notification_type":"permission_prompt"}
^+5000 {"hook_event_name":"PostToolUse","tool_name":"Bash"}
session finishes
@0 c
^1000 {"hook_event_name":"UserPromptSubmit"}
@+100x20 .
^+3000 {"hook_event_name":"Stop"}
session ends
@0 d
$2000
"#;
        let hub = Hub::new(Clock::fixed(), || {});
        let player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        ctl.sync();
        (ctl, player)
    }

    fn states(ctl: &Control) -> Vec<State> {
        ctl.hub.list().iter().map(|s| s.state()).collect()
    }

    #[test]
    fn hooks_say_when_an_agent_works_and_when_it_waits_for_the_user() {
        let (ctl, mut player) = agents();
        player.advance(&ctl.hub, 2400);
        let asks = ctl.hub.list()[1].clone();
        assert_eq!(asks.state(), State::Working);
        assert_eq!(asks.note().as_deref(), Some("Bash"));
        assert_eq!(asks.cwd().as_deref(), Some("/work/shop"));
        player.advance(&ctl.hub, 2500);
        assert_eq!(asks.state(), State::NeedsYou);
        assert_eq!(asks.note().as_deref(), Some("permission: Bash"));
        // It keeps waiting however long that takes, and looking at it does not answer it.
        player.advance(&ctl.hub, 7000);
        asks.set_watched(WINDOW, true);
        assert_eq!(asks.state(), State::NeedsYou);
        // The tool ran: the user answered.
        player.advance(&ctl.hub, 7500);
        assert_eq!(asks.state(), State::Working);
    }

    #[test]
    fn a_finished_turn_is_unseen_until_looked_at_and_quiet_thinking_is_still_work() {
        let (mut ctl, mut player) = agents();
        // Output stopped at 3100; the turn runs until 6100. Without hooks this would have
        // looked idle.
        player.advance(&ctl.hub, 5000);
        assert_eq!(states(&ctl)[2], State::Working);
        player.advance(&ctl.hub, 6100);
        assert_eq!(states(&ctl)[2], State::Unseen);
        run(&mut ctl, "jump:3");
        assert_eq!(states(&ctl)[2], State::Idle);
    }

    #[test]
    fn next_goes_to_who_waits_first_then_to_unseen_work() {
        let (mut ctl, mut player) = agents();
        player.advance(&ctl.hub, 6500);
        assert_eq!(
            states(&ctl),
            [State::Idle, State::NeedsYou, State::Unseen, State::Ended]
        );
        run(&mut ctl, "next");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 1));
        // Still waiting, so from elsewhere it comes first again; from itself, the unseen one.
        run(&mut ctl, "next");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 2));
        assert_eq!(states(&ctl)[2], State::Idle);
        run(&mut ctl, "next");
        assert_eq!(ctl.ui.cursor, 1);
        // Answered: nothing is left, and the overview says so.
        player.advance(&ctl.hub, 7500);
        run(&mut ctl, "toggle next");
        assert_eq!(ctl.ui.mode, Mode::Overview);
        assert!(ctl.ui.message.is_some());
        run(&mut ctl, "left");
        assert!(ctl.ui.message.is_none());
    }

    #[test]
    fn a_program_that_ended_unwatched_stays_until_closed_without_a_question() {
        let (mut ctl, mut player) = agents();
        player.advance(&ctl.hub, 3000);
        assert!(!ctl.reap());
        assert_eq!(states(&ctl)[3], State::Ended);
        run(&mut ctl, "jump:4 toggle close");
        assert!(!ctl.ui.confirm_close);
        assert_eq!(ctl.hub.list().len(), 3);
    }

    #[test]
    fn a_program_that_ended_in_front_of_the_user_leaves_at_once() {
        let (mut ctl, mut player) = agents();
        run(&mut ctl, "jump:4");
        player.advance(&ctl.hub, 3000);
        assert!(!ctl.reap());
        assert_eq!(ctl.hub.list().len(), 3);
        assert_eq!(ctl.ui.mode, Mode::Overview);
    }

    #[test]
    fn focus_by_id_zooms_into_that_session_and_ignores_unknown_ones() {
        let (mut ctl, _player) = five();
        let id = ctl.hub.list()[3].id;
        assert!(ctl.focus(id));
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 3));
        assert!(!ctl.focus(999));
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 3));
    }

    #[test]
    fn a_session_counts_as_watched_while_any_viewer_looks() {
        let (mut ctl, mut player) = agents();
        let finishes = ctl.hub.list()[2].clone();
        // A browser view looks at it; the window does not.
        finishes.set_watched(7, true);
        ctl.sync();
        player.advance(&ctl.hub, 6500);
        assert_eq!(finishes.state(), State::Idle);
    }

    #[test]
    fn scrolling_pages_back_and_forth_in_focus_only() {
        let text = "session long 40x10\n@0 start\\n\n@+10x60 line\\n\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 5000);
        let session = ctl.hub.list()[0].clone();
        let back = || session.with_screen(|s| s.scrollback());
        run(&mut ctl, "scroll:1");
        assert_eq!(back(), 0);
        run(&mut ctl, "open scroll:1 scroll:1");
        assert_eq!(back(), 18);
        run(&mut ctl, "scroll:-1");
        assert_eq!(back(), 9);
        // Never past the newest line or the oldest.
        run(&mut ctl, "scroll:-5");
        assert_eq!(back(), 0);
        run(&mut ctl, "scroll:99");
        assert_eq!(back(), 52);
    }

    #[test]
    fn a_dormant_tile_offers_to_start_there_and_can_be_hidden_without_a_question() {
        let text = "session one\n@0 a\nworktree spare main\nworktree other feat/x\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 5000);
        assert_eq!(states(&ctl), [State::Idle, State::Dormant, State::Dormant]);
        // Nobody waits in a dormant tile.
        run(&mut ctl, "next");
        assert_eq!(ctl.ui.mode, Mode::Overview);
        // Its folder does not exist here, so starting fails, and says so, and the tile stays.
        run(&mut ctl, "right open");
        assert_eq!(ctl.ui.mode, Mode::Overview);
        assert!(ctl
            .ui
            .message
            .as_deref()
            .unwrap()
            .contains("is not a folder"));
        assert_eq!(ctl.hub.list().len(), 3);
        run(&mut ctl, "close");
        assert!(!ctl.ui.confirm_close);
        assert_eq!(states(&ctl), [State::Idle, State::Dormant]);
    }

    #[test]
    fn marked_text_is_copied_and_without_a_mark_all_that_is_shown() {
        let text = "session log 30x6\n@0 first line\\r\\nsecond line   \\r\\nthird\\r\\n\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 5000);
        // Only the terminal in focus can be marked or copied.
        run(&mut ctl, "select:0,0,0,4 copy");
        assert_eq!(ctl.copied, None);
        run(&mut ctl, "open copy");
        assert_eq!(
            ctl.copied.take().as_deref(),
            Some("first line\nsecond line\nthird")
        );
        // Dragged backwards, across two lines; the mark is gone once copied.
        run(&mut ctl, "select:1,5,0,6");
        assert_eq!(ctl.ui.selection, Some(((0, 6), (1, 5))));
        run(&mut ctl, "copy");
        assert_eq!(ctl.copied.take().as_deref(), Some("line\nsecond"));
        assert_eq!(ctl.ui.selection, None);
        // Moving on drops a mark.
        run(&mut ctl, "select:0,0,0,4 scroll:1");
        assert_eq!(ctl.ui.selection, None);
    }

    #[test]
    fn an_agent_that_works_without_a_sign_for_long_is_called_quiet() {
        let text = concat!(
            "session one\n",
            "^0 {\"hook_event_name\":\"UserPromptSubmit\"}\n",
            "^1000 {\"hook_event_name\":\"PreToolUse\",\"tool_name\":\"Bash\"}\n",
            "@2000 running\n",
        );
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 60_000);
        let session = ctl.hub.list()[0].clone();
        assert_eq!(session.note().as_deref(), Some("Bash"));
        // Twelve minutes later nothing has come: still "working", but honestly so.
        ctl.hub.clock.set(2000 + 12 * 60_000);
        assert_eq!(session.state(), State::Working);
        assert_eq!(session.note().as_deref(), Some("Bash \u{b7} quiet 12m"));
        // Any sign ends the quiet.
        session.hook("{\"hook_event_name\":\"PostToolUse\"}");
        assert_eq!(session.note().as_deref(), Some("Bash"));
    }

    #[test]
    fn the_title_counts_who_waits_and_attention_is_asked_once_per_new_wait() {
        let text = concat!(
            "session one\n^1000 {\"hook_event_name\":\"PreToolUse\",\"tool_name\":\"AskUserQuestion\"}\n",
            "^3000 {\"hook_event_name\":\"PostToolUse\"}\n",
            "session two\n^2000 {\"hook_event_name\":\"PreToolUse\",\"tool_name\":\"ExitPlanMode\"}\n",
        );
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        assert_eq!(ctl.attention(), ("remora".to_string(), false));
        player.advance(&ctl.hub, 1500);
        assert_eq!(
            ctl.attention(),
            ("1 needs you \u{b7} remora".to_string(), true)
        );
        // Still the same one waiting: no second call for attention.
        assert!(!ctl.attention().1);
        player.advance(&ctl.hub, 2500);
        assert_eq!(
            ctl.attention(),
            ("2 need you \u{b7} remora".to_string(), true)
        );
        // One was answered: fewer wait, nothing new.
        player.advance(&ctl.hub, 3500);
        assert_eq!(
            ctl.attention(),
            ("1 needs you \u{b7} remora".to_string(), false)
        );
    }
}
