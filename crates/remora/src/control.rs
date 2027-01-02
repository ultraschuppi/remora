//! The window's side of the commands: `Ui::apply` decides what a command means for the
//! view, and this carries out what it asks of the sessions. It knows nothing about windows,
//! so the same commands can come from keys and the mouse, from a test, or from a script
//! that renders images.

use std::path::Path;
use std::sync::Arc;

pub use crate::board::Cmd;
use crate::board::{Effect, State};
use crate::hub::Hub;
use crate::session::Session;
use crate::ui::{Mode, Typed, Ui, VIEWS_MAX};

/// The window counts as one viewer of a session; browser views get other numbers.
pub const WINDOW: u32 = 0;

/// The narrowest a view of a split window gets, in points: about 70 columns of text.
const VIEW_MIN: f32 = 560.0;

/// A view of a split window that does not take the keys: what it shows, and the
/// terminal its cursor is on, so it stays there when the board is sorted anew.
struct View {
    ui: Ui,
    current: Option<u32>,
}

/// Where text from an input method went.
#[derive(Debug, PartialEq)]
pub enum ImeTo {
    /// Into the open line.
    Line,
    /// Typed into this terminal, as this text.
    Terminal(u32, String),
    /// Nowhere: the overview, a question on screen, or nothing to type.
    Nowhere,
}

pub struct Control {
    pub hub: Arc<Hub>,
    /// The view that takes the keys. In a split window the others stand in `rest`.
    pub ui: Ui,
    /// The other views of a split window (`d`), left to right, without the one in `ui`.
    rest: Vec<View>,
    /// Where `ui` stands among the views, counted from the left.
    at: usize,
    /// What `ui` showed at the end of the last command: board or focus, and the terminal.
    /// A view that goes to a terminal another view has open is put back to it.
    last: (Mode, Option<u32>),
    /// Text the user copied, until the window puts it on the clipboard.
    pub copied: Option<String>,
    /// A link the user clicked, until the window hands it to the browser.
    pub link: Option<String>,
    /// How many terminals waited for the user when `attention` last looked.
    waiting: usize,
    /// The terminal the cursor is on, and the one it was on before.
    current: Option<u32>,
    before: Option<u32>,
    /// Set once the window may close.
    pub quit: bool,
    /// True in a real run: the user's choices are kept in the state folder. A scenario
    /// or a test never writes there.
    pub keeps_settings: bool,
    /// When the terminals get the grid of a window that changed size (`window_resized`).
    fit_at: Option<u64>,
    /// Whether the row of numbered terminals stood at the top at the last refresh: it
    /// takes rows from the terminal in focus, and gives them back (#185).
    row_shown: bool,
}

/// How long the window keeps its size before the terminals get theirs.
const FIT_AFTER_MS: u64 = 150;

impl Control {
    pub fn new(hub: Arc<Hub>, mode: Mode) -> Control {
        Control {
            hub,
            ui: Ui::new(mode, 1.0),
            rest: Vec::new(),
            at: 0,
            last: (mode, None),
            copied: None,
            link: None,
            waiting: 0,
            current: None,
            before: None,
            quit: false,
            keeps_settings: false,
            fit_at: None,
            row_shown: false,
        }
    }

    /// The window changed size or scale. The terminals follow once it stands still: a size
    /// that is taken back at once cuts lines off the screen, and the program, which sees
    /// its old size again, never paints them anew.
    pub fn window_resized(&mut self, now: u64) {
        self.fit_at = Some(now + FIT_AFTER_MS);
    }

    /// Milliseconds until the terminals are due their new grid; none when nothing waits.
    pub fn fit_in(&self, now: u64) -> Option<u64> {
        self.fit_at.map(|at| at.saturating_sub(now))
    }

    /// The terminals have the window's grid now.
    pub fn fitted(&mut self) {
        self.fit_at = None;
    }

    /// In a real run: the user's own choices, from the state folder, are kept from now on.
    pub fn keep_settings(&mut self) {
        self.keeps_settings = true;
        self.ui.meter_on = crate::update::meter_on();
    }

    /// A key or click in the window: a restart when idle waits for calm, and a message
    /// stands until the next key.
    pub fn key_pressed(&mut self) {
        self.hub.note_input();
        self.ui.message = None;
    }

    /// `Ctrl+Shift+O`: the link that opens the browser view on the selected terminal, and
    /// a message that says it went there; or, when it cannot, a message that says why.
    pub fn browser_link(&mut self, web: Option<&crate::server::Web>) -> Option<String> {
        let Some(web) = web else {
            self.ui.message =
                Some("no browser view: remora started with --no-web, or its port was taken".into());
            return None;
        };
        if !web.built() {
            self.ui.message = Some("the browser view is not built: cargo xtask web".into());
            return None;
        }
        let Some(session) = self.selected() else {
            self.ui.message = Some("opened the browser view".into());
            return Some(web.overview_link());
        };
        self.ui.message = Some(format!(
            "opened \"{}\" in your browser",
            crate::ui::clip(&session.title(), 40)
        ));
        Some(web.link(session.id))
    }

    /// Text an input method hands over: dictation, or a composed word. It goes where a
    /// typed key would go (`Ui::ime_commit`, shared with the browser view). The user's
    /// dictation shortcut, then their Enter, are the keys (decision 86). Says where it went.
    pub fn ime_commit(&mut self, text: &str) -> ImeTo {
        self.key_pressed();
        let text = match self.ui.ime_commit(text) {
            Typed::Line => return ImeTo::Line,
            Typed::Nowhere => return ImeTo::Nowhere,
            Typed::Terminal(text) => text,
        };
        let Some(session) = self.selected() else {
            return ImeTo::Nowhere;
        };
        session.scroll(i32::MIN / 2);
        session.write(text.as_bytes());
        ImeTo::Terminal(session.id, text)
    }

    /// What an input method is still putting together; empty when it stopped.
    pub fn ime_preedit(&mut self, text: &str) {
        self.ui.ime_preedit(text);
    }

    /// The cursor of the terminal in focus, in window pixels, for the input method's window.
    pub fn ime_area(&self) -> Option<(f32, f32, f32, f32)> {
        let (row, col) = self.selected()?.with_screen(|s| s.cursor_position());
        self.ui.cell_rect(row, col)
    }

    pub fn selected(&self) -> Option<Arc<Session>> {
        self.hub.list().get(self.ui.cursor).cloned()
    }

    /// Call after the mode, the cursor or the session list changed: keeps the cursor on a
    /// session and tells each session whether the user is looking at it.
    /// Puts each view's cursor back on the terminal it was on, after the list was sorted
    /// anew.
    fn follow(&mut self) {
        let list = self.hub.list();
        let at = |id: Option<u32>| id.and_then(|id| list.iter().position(|s| s.id == id));
        if let Some(i) = at(self.current) {
            self.ui.cursor = i;
        }
        for v in &mut self.rest {
            if let Some(i) = at(v.current) {
                v.ui.cursor = i;
            }
        }
    }

    /// How many views the window is split into.
    pub fn views(&self) -> usize {
        self.rest.len() + 1
    }

    /// The view at this place from the left: the one with the keys or another.
    fn view(&self, k: usize) -> &Ui {
        match k.cmp(&self.at) {
            std::cmp::Ordering::Equal => &self.ui,
            std::cmp::Ordering::Less => &self.rest[k].ui,
            std::cmp::Ordering::Greater => &self.rest[k - 1].ui,
        }
    }

    fn view_mut(&mut self, k: usize) -> &mut Ui {
        match k.cmp(&self.at) {
            std::cmp::Ordering::Equal => &mut self.ui,
            std::cmp::Ordering::Less => &mut self.rest[k].ui,
            std::cmp::Ordering::Greater => &mut self.rest[k - 1].ui,
        }
    }

    /// The views without the keys, with their places from the left.
    fn others(&self) -> impl Iterator<Item = (usize, &Ui)> {
        (0..self.views())
            .filter(|k| *k != self.at)
            .map(|k| (k, self.view(k)))
    }

    /// Where each view stands in a window `w` wide: its left edge and its width, left to
    /// right, a small gap between them.
    pub fn view_rects(&self, w: f32) -> Vec<(f32, f32)> {
        let n = self.views();
        let gap = (6.0 * self.ui.scale).round();
        let vw = ((w - gap * (n - 1) as f32) / n as f32).floor();
        (0..n).map(|k| (k as f32 * (vw + gap), vw)).collect()
    }

    /// The view under this point of the window, if any (not the gap between two).
    fn view_at(&self, x: f32, w: f32) -> Option<(usize, (f32, f32))> {
        self.view_rects(w)
            .into_iter()
            .enumerate()
            .find(|(_, (vx, vw))| x >= *vx && x < vx + vw)
    }

    /// The cell of the terminal in focus in the view with the keys under this point of
    /// the window; a point beside that view counts as its nearest edge, as for a drag.
    pub fn cell_at(&self, x: f32, y: f32, w: f32) -> Option<(u16, u16)> {
        let (vx, vw) = self.view_rects(w)[self.at];
        self.ui.cell_at((x - vx).clamp(0.0, (vw - 1.0).max(0.0)), y)
    }

    /// The terminal the mouse wheel turns at this point, in whichever view it is in,
    /// and the cell under the point.
    /// The wheel turned `lines` (up when positive) with the mouse at `x`, `y`: the plan to
    /// remove a worktree scrolls while it is open, else the terminal under the mouse.
    pub fn wheel(&mut self, x: f32, y: f32, w: f32, h: f32, lines: i32) {
        // The plan to remove a worktree, or the list of those that could go: it moves.
        if self
            .ui
            .input
            .as_ref()
            .is_some_and(|i| i.remove || i.worktrees)
        {
            let step = if lines > 0 { Cmd::Up } else { Cmd::Down };
            for _ in 0..lines.unsigned_abs() {
                self.apply(step, w, h);
            }
            return;
        }
        if let Some((session, cell)) = self.wheel_at(x, y, w) {
            session.wheel(lines, cell);
        }
    }

    pub fn wheel_at(&self, x: f32, y: f32, w: f32) -> Option<(Arc<Session>, (u16, u16))> {
        let (k, (vx, _)) = self.view_at(x, w)?;
        let ui = self.view(k);
        if ui.mode != Mode::Focus {
            return None;
        }
        let session = self.hub.list().get(ui.cursor).cloned()?;
        Some((session, ui.cell_at(x - vx, y).unwrap_or((0, 0))))
    }

    /// Paints every view of the window, each in its own strip.
    pub fn draw<T: crate::board::Tile>(
        &mut self,
        r: &mut crate::render::Renderer,
        sessions: &[T],
        now: u64,
    ) {
        if self.rest.is_empty() {
            return self.ui.draw(r, sessions, now);
        }
        let (w, _) = r.size();
        for (k, (x, vw)) in self.view_rects(w).into_iter().enumerate() {
            let ui = self.view_mut(k);
            r.region(x, vw, |r| ui.draw(r, sessions, now));
        }
    }

    /// True while any view zooms.
    pub fn animating(&self, now: u64) -> bool {
        (0..self.views()).any(|k| self.view(k).animating(now))
    }

    /// The text size and the screen's scale hold for every view.
    pub fn set_zoom(&mut self, zoom: f32) {
        for k in 0..self.views() {
            self.view_mut(k).zoom = zoom;
        }
    }

    pub fn set_scale(&mut self, scale: f32) {
        for k in 0..self.views() {
            self.view_mut(k).scale = scale;
        }
    }

    /// Gives every terminal the grid the view wants for it: its view's whole width, or a
    /// column's while it stands beside others; one no view has open gets the grid it
    /// would have in the view with the keys. `grids` says, for a view of the given width,
    /// what each terminal in the list (board order) gets there (the window knows the
    /// font) and that view's whole grid.
    pub fn fit(
        &self,
        w: f32,
        grids: impl Fn(&Ui, f32, &[crate::board::Item]) -> (Vec<(u16, u16)>, (u16, u16)),
    ) {
        let list = self.hub.list();
        let items = crate::board::items(&list);
        let rects = self.view_rects(w);
        let (mut each, full) = grids(&self.ui, rects[self.at].1, &items);
        for (k, ui) in self.others() {
            let (theirs, _) = grids(ui, rects[k].1, &items);
            for i in ui.in_focus(&items) {
                each[i] = theirs[i];
            }
        }
        self.hub.resize_each(full, &list, &each);
    }

    pub fn sync(&mut self) {
        let list = self.hub.list();
        let last = list.len().saturating_sub(1);
        self.ui.cursor = self.ui.cursor.min(last);
        for v in &mut self.rest {
            v.ui.cursor = v.ui.cursor.min(last);
        }
        let items = crate::board::items(&list);
        self.settle(&items, &list);
        // Remember where the cursor is, and where it was before.
        let now = list.get(self.ui.cursor).map(|s| s.id);
        if now != self.current {
            let was = self
                .current
                .filter(|id| list.iter().any(|s| s.id == *id && !s.dormant));
            self.before = was.or(self.before);
            self.current = now;
        }
        for v in &mut self.rest {
            v.current = list.get(v.ui.cursor).map(|s| s.id);
        }
        self.share(&items);
        let n = self.views();
        for (i, s) in list.iter().enumerate() {
            let seen = (0..n).any(|k| {
                let ui = self.view(k);
                ui.mode == Mode::Focus && ui.cursor == i
            });
            s.set_watched(WINDOW, seen);
        }
        self.last = (self.ui.mode, self.current);
    }

    /// A terminal is open in one view at most (decision 77): when the view with the keys
    /// goes to one that another view has open, the keys go to that view, onto it, and
    /// this view is put back to what it showed before.
    fn settle(&mut self, items: &[crate::board::Item], list: &[Arc<Session>]) {
        let c = self.ui.cursor;
        let open =
            self.ui.mode == Mode::Focus && items.get(c).is_some_and(|i| i.state != State::Dormant);
        if !open {
            return;
        }
        let Some(k) = self
            .others()
            .find(|(_, ui)| ui.in_focus(items).contains(&c))
            .map(|(k, _)| k)
        else {
            return;
        };
        let (mode, id) = self.last;
        match id
            .and_then(|id| list.iter().position(|s| s.id == id))
            .filter(|i| *i != c)
        {
            Some(i) => {
                self.ui.cursor = i;
                self.ui.put(mode);
            }
            None => self.ui.put(Mode::Overview),
        }
        let came_from = self.current;
        self.current = list.get(self.ui.cursor).map(|s| s.id);
        self.set_active(k);
        self.ui.cursor = c;
        self.current = list.get(c).map(|s| s.id);
        // Back (`b`) goes to where the user came from.
        self.before = came_from
            .filter(|id| list.iter().any(|s| s.id == *id && !s.dormant))
            .or(self.before);
    }

    /// Tells each view how many there are, whether it takes the keys, and what the others
    /// have open. The view with the keys comes first, then the others from the left: each
    /// leaves out, beside its terminal, what an earlier one has open and the terminals
    /// the later ones are in.
    fn share(&mut self, items: &[crate::board::Item]) {
        let n = self.views();
        let order: Vec<usize> = std::iter::once(self.at)
            .chain((0..n).filter(|k| *k != self.at))
            .collect();
        let cursor = |ui: &Ui| {
            let open = ui.mode == Mode::Focus
                && items
                    .get(ui.cursor)
                    .is_some_and(|i| i.state != State::Dormant);
            open.then_some(ui.cursor)
        };
        let cursors: Vec<Option<usize>> = order.iter().map(|k| cursor(self.view(*k))).collect();
        let mut held: Vec<usize> = Vec::new();
        for (p, k) in order.iter().enumerate() {
            let later = cursors[p + 1..].iter().flatten().copied();
            let taken: Vec<usize> = held.iter().copied().chain(later).collect();
            let at = self.at;
            let ui = self.view_mut(*k);
            ui.taken = taken;
            ui.views = n;
            ui.keys_here = *k == at;
            held.extend(ui.in_focus(items));
        }
        // What the other views have open, for the marks under the lights.
        let open: Vec<Vec<usize>> = (0..n).map(|k| self.view(k).in_focus(items)).collect();
        for k in 0..n {
            let elsewhere: Vec<usize> = (0..n)
                .filter(|j| *j != k)
                .flat_map(|j| open[j].iter().copied())
                .collect();
            self.view_mut(k).elsewhere = elsewhere;
        }
    }

    /// The keys go to the view at this place from the left.
    fn set_active(&mut self, k: usize) {
        if k == self.at || k >= self.views() {
            return;
        }
        let mut all = std::mem::take(&mut self.rest);
        let ui = std::mem::replace(&mut self.ui, Ui::new(Mode::Overview, 1.0));
        all.insert(
            self.at,
            View {
                ui,
                current: self.current,
            },
        );
        let mut view = all.remove(k);
        view.ui.message = None;
        self.ui = view.ui;
        self.current = view.current;
        self.rest = all;
        self.at = k;
    }

    /// `d`: one more view, right of the one with the keys, on the board; it takes the
    /// keys. Not past `VIEWS_MAX`, and not narrower than `VIEW_MIN`.
    fn split(&mut self, w: f32) {
        let n = self.views();
        if n >= VIEWS_MAX {
            self.ui.message = Some(format!("{VIEWS_MAX} views at most: z for one"));
            return;
        }
        let gap = (6.0 * self.ui.scale).round();
        let each = (w - gap * n as f32) / (n + 1) as f32;
        if each < VIEW_MIN * self.ui.scale {
            self.ui.message = Some("no room for another view: the window is too narrow".into());
            return;
        }
        let fresh = self.ui.fresh_view();
        let old = std::mem::replace(&mut self.ui, fresh);
        self.rest.insert(
            self.at,
            View {
                ui: old,
                current: self.current,
            },
        );
        self.at += 1;
        self.sync();
    }

    /// `g`: the keys go to the next view, round and round.
    fn across(&mut self) {
        let n = self.views();
        if n < 2 {
            self.ui.message = Some("one view: d splits the window".into());
            return;
        }
        self.set_active((self.at + 1) % n);
        self.sync();
    }

    /// `z`: the view with the keys gets the whole window again.
    fn alone(&mut self) {
        self.rest.clear();
        self.at = 0;
        self.sync();
    }

    /// What the window should be called now, and whether one more terminal waits for the
    /// user than at the last call: the moment to ask for attention.
    pub fn attention(&mut self) -> (String, bool) {
        self.refresh();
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
        // Beside the selected terminal: in its worktree.
        let dir = self.selected().and_then(|s| s.group_dir());
        let started = if agent {
            let prompt = self.ui.submitted.take();
            let model = self.ui.submitted_model.take();
            self.hub
                .spawn_agent_with(dir.as_deref(), None, prompt.as_deref(), model)
        } else {
            self.hub.spawn(&[], dir.as_deref())
        };
        match started {
            Ok(session) => {
                self.focus(session.id);
            }
            Err(e) => self.ui.message = Some(e),
        }
    }

    /// Drops ended sessions. When the one in focus ended, the view goes back to the
    /// overview. Returns true when no session is left.
    pub fn reap(&mut self) -> bool {
        self.follow();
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
            // Another view whose terminal ended goes back to the board.
            for v in &mut self.rest {
                let gone = v.current.is_some_and(|id| !list.iter().any(|s| s.id == id));
                if gone && v.ui.mode == Mode::Focus {
                    v.ui.put(Mode::Overview);
                }
            }
            self.sync();
        }
        self.hub.deserted()
    }

    /// The user asks the window to close. With agents in a turn the overview asks first,
    /// naming them, since quitting cuts their turns off; otherwise it closes.
    fn ask_quit(&mut self) {
        let busy = self.hub.in_turn();
        if busy.is_empty() {
            self.quit = true;
            return;
        }
        self.set_mode(Mode::Overview);
        self.ui.confirm_quit = Some(quit_question(&busy));
    }

    /// Takes over what the hub knows about a newer remora: the header shows it for as
    /// long as it holds, and news (new commits, a build ready or failed) is also said
    /// once in the footer when it comes, so it is not missed.
    pub fn refresh(&mut self) {
        use crate::hub::Update;
        self.removal();
        self.ui.others = others(&self.hub);
        self.ui.launchers = self.hub.launchers();
        // Zoomed into a terminal: what changed in its worktree is seen. The band in focus
        // keeps it in the colour for news until the user leaves.
        let list = self.hub.list();
        let items = crate::board::items(&list);
        if let Some(key) = self.ui.focus_key(&items) {
            self.ui.hold_news(Some(&key));
            self.hub.team_look(&key);
        }
        let bands = |ui: &Ui| -> Vec<usize> {
            let keys = items.iter().map(|i| &i.group.key);
            keys.map(|k| ui.band_rows(k)).collect()
        };
        let before = bands(&self.ui);
        self.ui.team = self.hub.team_view();
        // A band that grew or shrank takes rows from its terminals, or gives them back;
        // so does the row of numbered terminals, coming or going.
        let row_shown = self.ui.row_h(&items) > 0.0;
        if bands(&self.ui) != before || row_shown != self.row_shown {
            self.row_shown = row_shown;
            self.window_resized(self.hub.clock.now());
        }
        self.ui.meter = self.hub.meter();
        // The hub redraws for a new second of load only while the chart is there.
        self.hub
            .meter_shown
            .store(self.ui.meter_on, std::sync::atomic::Ordering::Relaxed);
        let update = self.hub.update();
        // While a restart when idle counts down, the header says so, and how to stop it.
        let counting = self.hub.restart_note().is_some();
        let note = self.hub.header_note();
        if note != self.ui.update {
            // News once in the footer too; a countdown only in the header, where it ticks,
            // and a waiting update only when it first waits, not each time it says for what.
            let was = self.ui.update.as_deref();
            let quiet = counting
                || matches!(update, Update::Running(_))
                || was.is_some_and(|n| n.starts_with("restarting ") || update.waits_with(n));
            if let (Some(news), false) = (&note, quiet) {
                self.ui.message = Some(news.clone());
            }
            self.ui.update = note;
        }
        // The other views of a split window know the same; news is said once, where the
        // keys are.
        for v in &mut self.rest {
            if let Some(key) = v.ui.focus_key(&items) {
                v.ui.hold_news(Some(&key));
            }
            v.ui.others = self.ui.others.clone();
            v.ui.launchers = self.ui.launchers.clone();
            v.ui.team = self.ui.team.clone();
            v.ui.meter = self.ui.meter.clone();
            v.ui.meter_on = self.ui.meter_on;
            v.ui.update = self.ui.update.clone();
            if v.ui.mode == Mode::Focus {
                if let Some(s) = list.get(v.ui.cursor) {
                    self.hub.team_look(&s.group().key);
                }
            }
        }
    }

    /// Keeps the plan to remove a worktree and its line in step: the plan shows while
    /// the line is open, a line closed any way closes the plan, and what a removal came
    /// to is said once, closing the line.
    fn removal(&mut self) {
        let line = self.ui.input.as_ref().is_some_and(|i| i.remove);
        if !line && self.hub.removal_open() {
            self.hub.close_removal();
        }
        if let Some(said) = self.hub.take_removal_said() {
            if line {
                self.ui.input = None;
            }
            self.ui.message = Some(said);
        }
        let view = self.hub.removal_view();
        // Another plan in its place: from the top, where its note says what changed.
        let serial = |v: &Option<crate::board::RemovalView>| v.as_ref().map(|v| v.serial);
        if serial(&view) != serial(&self.ui.removal) {
            self.ui.removal_top = 0;
        }
        self.ui.removal = view;
        // The list of worktrees that could go, as read so far. After a plan opened from it
        // closes, the list is back.
        let list = self.hub.worktrees_view();
        let listing = self.ui.input.as_ref().is_some_and(|i| i.worktrees);
        match (&list, &self.ui.input) {
            (None, _) if listing => self.ui.input = None,
            (Some(_), None) => self.ui.input = Some(crate::ui::Input::worktrees()),
            _ => {}
        }
        self.ui.worktrees = list;
    }

    /// Carries out one command in a window of `w` x `h` pixels.
    pub fn apply(&mut self, cmd: Cmd, w: f32, h: f32) {
        // The user is busy in remora: a restart when idle waits for calm.
        self.hub.note_input();
        self.apply_view(cmd, w, h);
        self.removal();
        let open = self.ui.input.is_some() || self.rest.iter().any(|v| v.ui.input.is_some());
        self.hub.set_line_open(0, open);
    }

    /// What concerns the views of the window is done here; everything else goes to the
    /// view with the keys, as if it were the whole window.
    fn apply_view(&mut self, cmd: Cmd, w: f32, h: f32) {
        // A question or the list of keys takes the next key, whichever it is.
        let asking = self.ui.keys
            || self.ui.confirm_close
            || self.ui.confirm_quit.is_some()
            || self.ui.input.is_some();
        match cmd {
            Cmd::Split if !asking => return self.split(w),
            Cmd::Across if !asking => return self.across(),
            Cmd::Alone if !asking => return self.alone(),
            // A click in another view gives it the keys, and does nothing else there.
            Cmd::Click(x, y) => match self.view_at(x, w) {
                Some((k, _)) if k != self.at => {
                    self.set_active(k);
                    return self.sync();
                }
                Some((_, (vx, vw))) => return self.apply_cmd(Cmd::Click(x - vx, y), vw, h),
                None => return,
            },
            _ => {}
        }
        let (_, vw) = self.view_rects(w)[self.at];
        self.apply_cmd(cmd, vw, h);
    }

    /// Keeps an open line across a restart: what kind it is, what was typed, the model
    /// picked, and where (the selected worktree, and whether it starts in a bare tile).
    pub fn save_line(&self, file: &Path) {
        let Some(input) = self.ui.input.as_ref().filter(|i| !i.remove && !i.worktrees) else {
            let _ = std::fs::remove_file(file);
            return;
        };
        let list = self.hub.list();
        let items = crate::board::items(&list);
        let key = |i: usize| items.get(i).map(|it| it.group.key.clone());
        let line = serde_json::json!({
            "find": input.find, "parent": input.parent, "agent": input.agent,
            "launch": input.launch, "text": input.text, "model": input.model,
            "at": input.at.is_some(), "worktree": key(self.ui.cursor),
            "base": input.base.name(),
        });
        let _ = std::fs::write(file, line.to_string());
    }

    /// Opens the line saved before a restart again, once: the file goes.
    pub fn restore_line(&mut self, file: &Path) {
        let Ok(text) = std::fs::read_to_string(file) else {
            return;
        };
        let _ = std::fs::remove_file(file);
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            return;
        };
        let flag = |k: &str| v.get(k).and_then(|b| b.as_bool()).unwrap_or(false);
        let list = self.hub.list();
        let items = crate::board::items(&list);
        let here = v
            .get("worktree")
            .and_then(|k| k.as_str())
            .and_then(|k| items.iter().position(|it| it.group.key == k));
        if let Some(i) = here {
            self.ui.cursor = i;
        }
        // A bare tile to start in, only if that worktree is still one.
        let at = here.filter(|i| flag("at") && items[*i].state == crate::board::State::Dormant);
        self.ui.input = Some(crate::ui::Input {
            find: flag("find"),
            parent: flag("parent"),
            agent: flag("agent"),
            launch: flag("launch"),
            remove: false,
            worktrees: false,
            at,
            text: v
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            pick: 0,
            model: v.get("model").and_then(|m| m.as_u64()).unwrap_or(0) as usize,
            base: v
                .get("base")
                .and_then(|b| b.as_str())
                .and_then(crate::board::Base::parse)
                .unwrap_or_default(),
        });
        self.ui.mode = Mode::Overview;
        // Where the line was: the selection follows it from here on.
        self.sync();
        self.hub.set_line_open(0, true);
    }

    fn apply_cmd(&mut self, cmd: Cmd, w: f32, h: f32) {
        // Asked again while the question is up: the user means it.
        if cmd == Cmd::Quit && self.ui.confirm_quit.is_none() {
            return self.ask_quit();
        }
        // What find offers off the board, as it is now, not as last drawn.
        self.ui.others = others(&self.hub);
        if cmd == Cmd::Launch {
            self.ui.launchers = self.hub.launchers();
        }
        // A picker opens: what `default` means is found out now, once, not on every frame.
        if matches!(cmd, Cmd::Agent | Cmd::NewWork | Cmd::Launch) {
            self.hub.resolve_default_models();
            self.ui.default_models = self.hub.default_models();
        }
        self.follow();
        let list = self.hub.list();
        let tiles = crate::board::items(&list);
        match self.ui.apply(cmd, &tiles, w, h, self.hub.clock.now()) {
            Effect::Meter(on) => {
                if self.keeps_settings {
                    if let Err(e) = crate::update::set_meter(on) {
                        self.ui.message = Some(format!("could not keep that: {e}"));
                    }
                }
            }
            Effect::Back => {
                if let Some(id) = self.before {
                    self.focus(id);
                }
            }
            Effect::NewWork(i) => {
                let text = self.ui.submitted.take().unwrap_or_default();
                let (name, prompt) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
                let from = list.get(i).and_then(|s| s.group_dir());
                let prompt = Some(prompt.trim()).filter(|p| !p.is_empty());
                let model = self.ui.submitted_model.take();
                let base = std::mem::take(&mut self.ui.submitted_base);
                // Git runs apart: the window never waits for a checkout or a fetch.
                match self
                    .hub
                    .start_worktree(from.as_deref(), name, prompt, model, base)
                {
                    Ok(session) => {
                        self.focus(session.id);
                    }
                    Err(e) => self.ui.message = Some(e),
                }
            }
            // Git is read apart: the plan fills in while the window goes on.
            Effect::Remove(i) => {
                // The worktree the tile stands under; git says what it is, a scenario says
                // it for a folder that is not there.
                let key = list.get(i).map(|s| s.group().key).filter(|k| !k.is_empty());
                let opened = match key {
                    Some(key) => self.hub.open_removal(Path::new(&key), &key),
                    None => Err("no worktree here to remove".into()),
                };
                if let Err(e) = opened {
                    self.ui.input = None;
                    self.ui.message = Some(e);
                }
            }
            Effect::ConfirmRemove => {
                let word = self.ui.submitted.take().unwrap_or_default();
                if let Err(e) = self.hub.confirm_removal(&word) {
                    self.ui.message = Some(e);
                }
            }
            Effect::CancelRemove => self.hub.close_removal(),
            Effect::Worktrees => self.hub.open_worktree_list(),
            Effect::CloseWorktrees => self.hub.close_worktree_list(),
            Effect::RemoveListed => {
                let path = self.ui.worktrees_pick.clone().unwrap_or_default();
                if let Err(e) = self.hub.open_removal(Path::new(&path), &path) {
                    self.ui.input = Some(crate::ui::Input::worktrees());
                    self.ui.message = Some(e);
                }
            }
            Effect::None => {}
            Effect::Quit => self.quit = true,
            Effect::Start(agent) => self.new_session(agent),
            Effect::Copy(i, span) => {
                let text = list[i].with_screen(|s| crate::board::copy_text(s, span));
                if !text.is_empty() {
                    self.copied = Some(text);
                }
            }
            Effect::Link(i, row, col) => {
                self.link = list[i].link_at(row, col);
            }
            Effect::Thread(i) => match list[i].pr().and_then(|p| p.thread) {
                Some(url) => self.link = Some(url),
                None => self.ui.message = Some(crate::board::NO_THREAD.into()),
            },
            Effect::Pr(i) => match list[i].pr().and_then(|p| p.url) {
                Some(url) => self.link = Some(url),
                None => self.ui.message = Some(crate::board::NO_PR.into()),
            },
            Effect::Scroll(i, pages) => {
                let (_, rows) = list[i].grid();
                // One line stays in sight, to keep one's place.
                list[i].scroll(pages * (rows as i32 - 1).max(1));
            }
            Effect::StartAt(i, agent) => match self.hub.wake_dormant_with(
                list[i].id,
                agent,
                self.ui.submitted.take().as_deref(),
                self.ui.submitted_model.take(),
            ) {
                Ok(session) => {
                    self.focus(session.id);
                }
                Err(e) => self.ui.message = Some(e),
            },
            // The list changes order: every view stays on its terminal, not on its place,
            // or another view's keys go to another terminal.
            Effect::Move(i, step) => {
                if self.hub.move_session(list[i].id, step) {
                    self.follow();
                }
            }
            Effect::MoveBand(i, step) => {
                if self.hub.move_band(&list[i].group().key, step) {
                    self.follow();
                }
            }
            Effect::Parent(i) => {
                let key = list.get(i).map(|s| s.group().key);
                if let (Some(key), Some(choice)) = (key, self.ui.chosen_parent.take()) {
                    if let Err(e) = self.hub.choose_parent(&key, choice) {
                        self.ui.message = Some(e);
                    } else {
                        self.follow();
                    }
                }
            }
            Effect::BringIn(j) => {
                let key = self.ui.others.get(j).map(|o| o.key.clone());
                if let Some(tile) = key.and_then(|key| self.hub.bring_in(&key)) {
                    let list = self.hub.list();
                    if let Some(i) = list.iter().position(|s| s.id == tile.id) {
                        self.ui.cursor = i;
                    }
                }
                self.refresh();
            }
            Effect::Number(i, number) => {
                if let Err(why) = self.hub.give_number(list[i].id, number) {
                    self.ui.message = Some(why);
                }
            }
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

/// The worktrees off the board, as find shows them.
pub fn others(hub: &Hub) -> Vec<crate::board::Other> {
    hub.others()
        .into_iter()
        .map(|(dir, branch)| crate::board::Other {
            name: dir
                .file_name()
                .map_or_else(|| dir.to_string_lossy(), |n| n.to_string_lossy())
                .into_owned(),
            branch,
            key: crate::hub::group_key(&dir),
        })
        .collect()
}

/// "quit? 2 agents are mid-turn: a, b. Quitting cuts their turns off."
pub fn quit_question(busy: &[Arc<Session>]) -> String {
    format!("quit? {}", busy_text(busy, "Quitting"))
}

/// "2 agents are mid-turn: a, b. Restarting cuts their turns off." Shared by the window's
/// question and `remora ctl restart`. An agent waiting for an answer is mid-turn too.
/// Three names at most, so the keys to answer stay in sight.
pub fn busy_text(busy: &[Arc<Session>], doing: &str) -> String {
    let (who, them) = match busy.len() {
        1 => ("1 agent is".to_string(), "its turn"),
        n => (format!("{n} agents are"), "their turns"),
    };
    format!("{who} mid-turn: {}. {doing} cuts {them} off.", names(busy))
}

/// The first three sessions by title, and how many more there are.
pub fn names(sessions: &[Arc<Session>]) -> String {
    let mut names: Vec<String> = sessions
        .iter()
        .take(3)
        .map(|s| crate::ui::clip(&s.title(), 24))
        .collect();
    if sessions.len() > 3 {
        names.push(format!("{} more", sessions.len() - 3));
    }
    names.join(", ")
}

/// Hands a link to the system's browser. Only links `allowed_url` lets through, and
/// never through a shell: the link is one argument of a program that opens it.
pub fn open_link(url: &str) -> Result<(), String> {
    if !crate::board::allowed_url(url) {
        return Err("not a web link".into());
    }
    let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
        ("rundll32", vec!["url.dll,FileProtocolHandler", url])
    } else if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else {
        ("xdg-open", vec![url])
    };
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot open the link: {e}"))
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
            for cmd in Cmd::parse_steps(word).unwrap() {
                ctl.apply(cmd, W, H);
            }
        }
    }

    #[test]
    fn a_click_on_the_row_in_the_right_half_of_a_split_window_opens_there() {
        let (mut ctl, _player) = five();
        let ids: Vec<u32> = ctl.hub.list().iter().map(|s| s.id).collect();
        ctl.hub.give_number(ids[1], 0).unwrap();
        ctl.hub.give_number(ids[3], 5).unwrap();
        ctl.sync();
        // d: the right view has the keys, on the board.
        run(&mut ctl, "split");
        assert_eq!((ctl.views(), ctl.at), (2, 1));
        let (vx, vw) = ctl.view_rects(W)[1];
        // As a frame of that view would have drawn its row: at its top, in its own width.
        let cw = 7.0;
        ctl.ui.row_at = Some((44.0, cw));
        let items = crate::board::items(&ctl.hub.list());
        let row = ctl.ui.row_layout(&items, vw, cw);
        let five_at = row.iter().find(|e| e.number == 5).unwrap();
        let x = vx + (five_at.from + five_at.to) / 2.0;
        ctl.apply(Cmd::Click(x, 50.0), W, H);
        assert_eq!(ctl.at, 1, "the keys stay in the right view");
        assert_eq!(ctl.ui.mode, Mode::Focus);
        assert_eq!(ctl.selected().map(|s| s.id), Some(ids[3]));
        // The left view did not move.
        assert_eq!(ctl.view(0).mode, Mode::Overview);
    }

    #[test]
    fn a_number_given_on_the_board_stays_with_its_terminal_wherever_it_moves() {
        let (mut ctl, _player) = five();
        let id_at = |ctl: &Control, i: usize| ctl.hub.list()[i].id;
        let c = id_at(&ctl, 2);
        // `k` then `3` on the third tile: the hub has it, the board says so.
        run(&mut ctl, "right right number jump:3");
        assert_eq!(ctl.hub.get(c).unwrap().number(), Some(3));
        assert!(ctl.ui.message.clone().unwrap().starts_with("3 is"));
        // Its tile moves; 3 still opens it, and 1 (nobody's) does nothing.
        assert!(ctl.hub.move_session(c, -2));
        run(&mut ctl, "jump:1");
        assert_eq!(ctl.ui.mode, Mode::Overview);
        run(&mut ctl, "jump:3");
        assert_eq!(ctl.ui.mode, Mode::Focus);
        assert_eq!(ctl.selected().map(|s| s.id), Some(c));
        // Given to another from a terminal's board again: it moves there.
        run(&mut ctl, "toggle right number jump:3");
        let numbered: Vec<u32> = ctl
            .hub
            .list()
            .iter()
            .filter(|s| s.number() == Some(3))
            .map(|s| s.id)
            .collect();
        assert_eq!(numbered.len(), 1);
        assert_ne!(numbered[0], c);
        // Taken back: digits count worktrees again.
        run(&mut ctl, "number jump:3");
        assert!(ctl.hub.list().iter().all(|s| s.number().is_none()));
    }

    #[test]
    fn a_picker_shows_what_default_means_as_found_when_it_opens() {
        use crate::model::Resolved;
        let text = "session shop\n\
                    ^0 {\"hook_event_name\":\"Stop\",\"cwd\":\"/home/me/src/shop\"}\n@0 x\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        player.advance(&hub, 100);
        let mut ctl = Control::new(hub.clone(), Mode::Overview);
        ctl.sync();
        let tab = |ctl: &Control| {
            let list = ctl.hub.list();
            let bottom = ctl.ui.bottom(&crate::board::items(&list));
            bottom
                .hints
                .into_iter()
                .find(|h| h.key == "tab")
                .map(|h| h.does)
        };
        // Nothing to go by (a test has no files to look in): `default` alone.
        run(&mut ctl, "agent");
        assert_eq!(tab(&ctl).as_deref(), Some("model: default"));
        run(&mut ctl, "cancel");
        // What it means is found as the picker opens, and stays while it is open.
        hub.set_default_model(Some(Resolved::Set("opus".into())));
        run(&mut ctl, "agent");
        assert_eq!(tab(&ctl).as_deref(), Some("model: default (opus)"));
        hub.set_default_model(Some(Resolved::Set("sonnet".into())));
        assert_eq!(tab(&ctl).as_deref(), Some("model: default (opus)"));
        // A model picked by name is just its name; the order of Tab is as before.
        run(&mut ctl, "down");
        assert_eq!(tab(&ctl).as_deref(), Some("model: opus"));
        run(&mut ctl, "cancel");
        // Only seen in a conversation: said so.
        hub.set_default_model(Some(Resolved::Last("claude-sonnet-5-5".into())));
        run(&mut ctl, "new-work");
        assert_eq!(
            tab(&ctl).as_deref(),
            Some("model: default (last: claude-sonnet-5-5)")
        );
        run(&mut ctl, "cancel");
        hub.set_default_model(Some(Resolved::Unknown));
        run(&mut ctl, "agent");
        assert_eq!(
            tab(&ctl).as_deref(),
            Some("model: default (Claude Code's own)")
        );
    }

    #[test]
    fn quitting_asks_first_while_an_agent_is_in_a_turn() {
        let text = "session busy\n@0 \\e]0;migrate\\x07\n\
                    ^0 {\"hook_event_name\":\"UserPromptSubmit\"}\n\
                    session calm\n@0 calm\n\
                    ^0 {\"hook_event_name\":\"UserPromptSubmit\"}\n\
                    ^+10 {\"hook_event_name\":\"Stop\"}\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        player.advance(&hub, 100);
        let mut ctl = Control::new(hub.clone(), Mode::Focus);
        ctl.sync();

        // From a terminal in focus: back to the overview, with the question.
        run(&mut ctl, "quit");
        assert!(!ctl.quit);
        assert_eq!(ctl.ui.mode, Mode::Overview);
        let question = ctl.ui.confirm_quit.clone().unwrap();
        assert_eq!(
            question,
            "quit? 1 agent is mid-turn: migrate. Quitting cuts its turn off."
        );
        // Any other key: no.
        run(&mut ctl, "other");
        assert!(!ctl.quit && ctl.ui.confirm_quit.is_none());
        // Yes: quit.
        run(&mut ctl, "quit yes");
        assert!(ctl.quit);

        // Nobody in a turn: no question.
        let mut ctl = Control::new(hub.clone(), Mode::Overview);
        hub.list()[0].hook(r#"{"hook_event_name":"Stop"}"#);
        run(&mut ctl, "quit");
        assert!(ctl.quit && ctl.ui.confirm_quit.is_none());
    }

    #[test]
    fn news_about_remora_shows_in_the_header_and_is_said_once() {
        use crate::hub::Update;
        let hub = Hub::new(Clock::fixed(), || {});
        hub.add_scripted("calm", 20, 5);
        let mut ctl = Control::new(hub.clone(), Mode::Overview);
        ctl.refresh();
        assert_eq!(
            (ctl.ui.update.as_deref(), ctl.ui.message.as_deref()),
            (None, None)
        );

        hub.set_update(Update::Behind(3));
        ctl.refresh();
        let note = "3 new commits for remora: remora update";
        assert_eq!(ctl.ui.update.as_deref(), Some(note));
        assert_eq!(ctl.ui.message.as_deref(), Some(note));
        // Said once: any key clears the footer, the header keeps it.
        run(&mut ctl, "other");
        ctl.refresh();
        assert_eq!(ctl.ui.message, None);
        assert_eq!(ctl.ui.update.as_deref(), Some(note));

        // While it builds, only the header follows along.
        hub.set_update(Update::Running("building".into()));
        ctl.refresh();
        assert_eq!(ctl.ui.update.as_deref(), Some("updating remora: building"));
        assert_eq!(ctl.ui.message, None);

        hub.set_update(Update::Ready("4f2c9e1".into()));
        ctl.refresh();
        let ready = "remora 4f2c9e1 is built: remora ctl restart";
        assert_eq!(ctl.ui.message.as_deref(), Some(ready));
        // No key updates or restarts remora: nothing changes on its own.
        assert!(!hub.restart_due());
    }

    #[test]
    fn a_waiting_update_is_news_once_and_then_quietly_says_what_holds_it() {
        use crate::hub::Update;
        let hub = Hub::new(Clock::fixed(), || {});
        let agent = hub.add_scripted("agent", 20, 5);
        agent.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        let mut ctl = Control::new(hub.clone(), Mode::Overview);
        hub.set_update(Update::Waiting("4f2c9e1".into()));
        ctl.refresh();
        let idle = "remora 4f2c9e1 is built: restart when idle";
        assert_eq!(ctl.ui.message.as_deref(), Some(idle));
        run(&mut ctl, "other");
        ctl.refresh();
        assert_eq!(ctl.ui.message, None);

        // The turn ends with a subagent still running: the header says so, the footer not.
        agent.hook(r#"{"hook_event_name":"Stop","background":1}"#);
        ctl.refresh();
        let held = "remora 4f2c9e1 is built: waits for background work (1 terminal)";
        assert_eq!(ctl.ui.update.as_deref(), Some(held));
        assert_eq!(ctl.ui.message, None);
        // The work ends and wakes the agent: back to the turn, quietly too.
        agent.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        ctl.refresh();
        assert_eq!(ctl.ui.update.as_deref(), Some(idle));
        assert_eq!(ctl.ui.message, None);
    }

    #[test]
    fn arrows_move_inside_the_grid_and_stop_at_its_edges() {
        let (mut ctl, _) = five();
        run(&mut ctl, "left up");
        assert_eq!(ctl.ui.cursor, 0);
        run(&mut ctl, "right right right");
        assert_eq!(ctl.ui.cursor, 3, "right walks on into the next row");
        run(&mut ctl, "up");
        assert_eq!(ctl.ui.cursor, 0);
        run(&mut ctl, "right right down");
        assert_eq!(
            ctl.ui.cursor, 4,
            "down goes to the row below, to the nearest tile"
        );
        run(&mut ctl, "left down right right");
        assert_eq!(ctl.ui.cursor, 4);
    }

    #[test]
    fn open_and_toggle_switch_between_overview_and_focus() {
        let (mut ctl, _) = five();
        run(&mut ctl, "right open");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 1));
        run(&mut ctl, "left right");
        assert_eq!(ctl.ui.cursor, 1, "in focus the keys belong to the terminal");
        run(&mut ctl, "toggle");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Overview, 1));
        run(&mut ctl, "jump:1");
        assert_eq!((ctl.ui.mode, ctl.ui.cursor), (Mode::Focus, 0));
        run(&mut ctl, "toggle jump:9");
        assert_eq!(ctl.ui.mode, Mode::Overview, "there is no ninth session");
    }

    #[test]
    fn shift_up_and_down_move_the_band_and_the_selection_stays_on_its_tile() {
        let hub = Hub::new(Clock::fixed(), || {});
        for name in ["shop", "shop-auth", "shop-ui", "billing"] {
            hub.add_dormant(Path::new(&format!("/work/{name}")), None);
        }
        let mut ctl = Control::new(hub, Mode::Overview);
        ctl.sync();
        let names = |ctl: &Control| -> String {
            let list = ctl.hub.list();
            let names: Vec<String> = list.iter().map(|s| s.group().name).collect();
            names.join(" ")
        };
        let selected = |ctl: &Control| ctl.hub.list()[ctl.ui.cursor].group().name;
        assert_eq!(names(&ctl), "shop shop-auth shop-ui billing");
        // At the top level the family moves as a whole.
        ctl.ui.cursor = 3;
        ctl.sync();
        run(&mut ctl, "band:-1");
        assert_eq!(names(&ctl), "billing shop shop-auth shop-ui");
        assert_eq!((ctl.ui.cursor, selected(&ctl).as_str()), (0, "billing"));
        run(&mut ctl, "band:-1");
        assert_eq!(names(&ctl), "billing shop shop-auth shop-ui", "the first");
        run(&mut ctl, "band:1");
        assert_eq!(names(&ctl), "shop shop-auth shop-ui billing");
        assert_eq!(selected(&ctl), "billing");
        // Nested: only among the worktrees of the same parent.
        ctl.ui.cursor = 2;
        ctl.sync();
        run(&mut ctl, "band:-1");
        assert_eq!(names(&ctl), "shop shop-ui shop-auth billing");
        assert_eq!((ctl.ui.cursor, selected(&ctl).as_str()), (1, "shop-ui"));
        run(&mut ctl, "band:-1");
        assert_eq!(
            names(&ctl),
            "shop shop-ui shop-auth billing",
            "not past shop"
        );
    }

    #[test]
    fn shift_and_an_arrow_move_the_tile_and_the_selection_goes_with_it() {
        let (mut ctl, _) = five();
        let ids = |ctl: &Control| ctl.hub.list().iter().map(|s| s.id).collect::<Vec<u32>>();
        let was = ids(&ctl);
        // The second terminal becomes the first: the large tile.
        run(&mut ctl, "right move:-1");
        assert_eq!(ctl.ui.cursor, 0);
        assert_eq!(ids(&ctl)[..2], [was[1], was[0]]);
        // At the end of its worktree it stays.
        run(&mut ctl, "move:-1");
        assert_eq!((ctl.ui.cursor, ids(&ctl)[0]), (0, was[1]));
        // And back, a step at a time.
        run(&mut ctl, "move:1 move:1");
        assert_eq!(ctl.ui.cursor, 2);
        assert_eq!(ids(&ctl)[..3], [was[0], was[2], was[1]]);
        // In a terminal the keys are the terminal's: nothing moves.
        run(&mut ctl, "open move:-1");
        assert_eq!(ids(&ctl)[..3], [was[0], was[2], was[1]]);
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
        // The first terminal is the large tile; the second stands right of it.
        run(&mut ctl, "click:800,150");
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
    fn the_load_and_busy_words_of_a_scenario_reach_the_board() {
        let hub = Hub::new(Clock::fixed(), || {});
        let text =
            "session build\nbusy 180\n@0 x\nsession docs\n@0 y\nload 5 400\nload 250 410 140\n";
        Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        ctl.sync();
        ctl.refresh();
        let meter = ctl.ui.meter.clone().unwrap();
        assert_eq!(meter.bars, [0.02, 1.0]);
        assert_eq!(meter.label, "cpu 250% \u{b7} 410M \u{b7} 140ms");
        assert!(meter.loud);
        let list = ctl.hub.list();
        assert_eq!((list[0].busy(), list[1].busy()), (Some(180), None));
        // A scenario keeps no settings: `m` only hides the chart here.
        run(&mut ctl, "meter");
        assert!(!ctl.ui.meter_on && !ctl.keeps_settings);
        ctl.refresh();
        assert!(!ctl
            .hub
            .meter_shown
            .load(std::sync::atomic::Ordering::Relaxed));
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
        run(&mut ctl, "right open");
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
^1000 {"hook_event_name":"UserPromptSubmit"}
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
        run(&mut ctl, "right right open");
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
        run(&mut ctl, "right right right close");
        assert!(!ctl.ui.confirm_close);
        assert_eq!(ctl.hub.list().len(), 3);
    }

    #[test]
    fn a_program_that_ended_in_front_of_the_user_leaves_at_once() {
        let (mut ctl, mut player) = agents();
        run(&mut ctl, "right right right open");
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
    fn dictated_text_goes_where_a_key_would_and_never_presses_enter() {
        let text = "session one 40x10\n@0 $ \n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 5000);
        let id = ctl.hub.list()[0].id;
        // In the overview letters are commands: dictation goes nowhere, and shows nowhere.
        ctl.ime_preedit("fix the");
        assert_eq!(ctl.ui.preedit, None);
        assert_eq!(ctl.ime_commit("fix the tests"), ImeTo::Nowhere);
        // In focus it is typed into the terminal, a line break turned into a space.
        run(&mut ctl, "open");
        ctl.ime_preedit("fix the");
        assert_eq!(ctl.ui.preedit.as_deref(), Some("fix the"));
        assert_eq!(
            ctl.ime_commit("fix the tests\nplease"),
            ImeTo::Terminal(id, "fix the tests please".into())
        );
        assert_eq!(ctl.ui.preedit, None);
        // A dictation that stops shows nothing more.
        ctl.ime_preedit("half");
        ctl.ime_preedit("");
        assert_eq!(ctl.ui.preedit, None);
        assert_eq!(ctl.ime_commit(""), ImeTo::Nowhere);
        // An open line takes it, on its line.
        run(&mut ctl, "find");
        assert_eq!(ctl.ime_commit("one"), ImeTo::Line);
        assert_eq!(ctl.ui.input.as_ref().unwrap().text, "one");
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

    /// Three worktrees: `shop` with a shell, `billing` with three terminals of which one
    /// waits, `invoices` (which came from billing) with one, and `spare` with none.
    fn work() -> Control {
        let text = r#"
session shell
^0 {"hook_event_name":"SessionEnd","cwd":"/home/me/src/shop"}
session invoices-agent
^0 {"hook_event_name":"UserPromptSubmit","cwd":"/home/me/src/shop-wt/invoices"}
session billing-shell
^0 {"hook_event_name":"SessionEnd","cwd":"/home/me/src/shop-wt/billing"}
session billing-agent
branch feat/billing
^0 {"hook_event_name":"UserPromptSubmit","cwd":"/home/me/src/shop-wt/billing"}
^1000 {"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion"}
session billing-tests
^0 {"hook_event_name":"UserPromptSubmit","cwd":"/home/me/src/shop-wt/billing"}
under invoices billing
worktree spare spike/search
"#;
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 5000);
        ctl.sync();
        ctl
    }

    fn names(ctl: &Control) -> Vec<String> {
        ctl.hub.list().iter().map(|s| s.name.clone()).collect()
    }

    fn at(ctl: &Control) -> String {
        ctl.selected().map(|s| s.name.clone()).unwrap_or_default()
    }

    #[test]
    fn terminals_stand_together_by_worktree_and_a_child_follows_its_parent() {
        let ctl = work();
        assert_eq!(
            names(&ctl),
            [
                "shell",
                "billing-shell",
                "billing-agent",
                "billing-tests",
                "invoices-agent",
                "spare"
            ]
        );
        let groups: Vec<(String, u8)> = ctl
            .hub
            .list()
            .iter()
            .map(|s| (s.group().name, s.group().depth))
            .collect();
        assert_eq!(groups[0], ("shop".to_string(), 0));
        assert_eq!(groups[1], ("billing".to_string(), 0));
        assert_eq!(groups[4], ("invoices".to_string(), 1));
        assert_eq!(groups[5], ("spare".to_string(), 0));
        assert_eq!(
            ctl.hub.list()[2].group().branch.as_deref(),
            Some("feat/billing")
        );
    }

    #[test]
    fn a_number_goes_to_a_worktree_and_to_what_presses_most_there() {
        let mut ctl = work();
        run(&mut ctl, "jump:2");
        assert_eq!(
            (ctl.ui.mode, at(&ctl).as_str()),
            (Mode::Focus, "billing-agent")
        );
        // From inside a terminal too, and on to a worktree without one: that shows in
        // the overview, where a shell can be started in it.
        run(&mut ctl, "jump:3");
        assert_eq!(
            (ctl.ui.mode, at(&ctl).as_str()),
            (Mode::Focus, "invoices-agent")
        );
        run(&mut ctl, "jump:4");
        assert_eq!((ctl.ui.mode, at(&ctl).as_str()), (Mode::Overview, "spare"));
        run(&mut ctl, "jump:9");
        assert_eq!(at(&ctl), "spare");
    }

    /// What the view at this place from the left shows: board or focus, and its terminal.
    fn view_of(ctl: &Control, k: usize) -> (Mode, String) {
        let ui = ctl.view(k);
        (ui.mode, ctl.hub.list()[ui.cursor].name.clone())
    }

    #[test]
    fn a_split_window_has_views_that_work_alone_and_never_open_a_terminal_twice() {
        let mut ctl = work();
        run(&mut ctl, "jump:2");
        // d: a second view on the right, on the board, with the keys.
        run(&mut ctl, "split");
        assert_eq!((ctl.views(), ctl.at), (2, 1));
        assert_eq!(view_of(&ctl, 0), (Mode::Focus, "billing-agent".into()));
        assert_eq!(view_of(&ctl, 1), (Mode::Overview, "billing-agent".into()));
        assert!(ctl.ui.keys_here && !ctl.view(0).keys_here);
        assert!(ctl.view(0).views == 2 && ctl.ui.views == 2);

        // It works on its own: another worktree opens here, the left one stays.
        run(&mut ctl, "jump:3");
        assert_eq!(view_of(&ctl, 1), (Mode::Focus, "invoices-agent".into()));
        assert_eq!(view_of(&ctl, 0), (Mode::Focus, "billing-agent".into()));

        // Stepping onto the terminal the left view has open moves the keys there; this
        // view stays as it was.
        run(&mut ctl, "sibling:-1");
        assert_eq!(at(&ctl), "billing-tests");
        run(&mut ctl, "sibling:-1");
        assert_eq!(ctl.at, 0, "the keys went to the left view");
        assert_eq!(at(&ctl), "billing-agent");
        assert_eq!(view_of(&ctl, 1), (Mode::Focus, "billing-tests".into()));
        // Back goes to where one came from: in the right view, so the keys go along.
        run(&mut ctl, "back");
        assert_eq!((ctl.at, at(&ctl).as_str()), (1, "billing-tests"));

        // g: the keys go round the views; on the board the view is put back on the board.
        run(&mut ctl, "across");
        assert_eq!((ctl.at, at(&ctl).as_str()), (0, "billing-agent"));
        // Side by side leaves out what the other view has open.
        run(&mut ctl, "beside");
        let names: Vec<String> = ctl
            .ui
            .shown(&crate::board::items(&ctl.hub.list()))
            .iter()
            .map(|i| ctl.hub.list()[*i].name.clone())
            .collect();
        assert_eq!(names, ["billing-shell", "billing-agent"]);
        run(&mut ctl, "beside");

        // A click in the other view gives it the keys and nothing else.
        run(&mut ctl, &format!("click:{},{}", W - 20.0, H / 2.0));
        assert_eq!((ctl.at, at(&ctl).as_str()), (1, "billing-tests"));
        run(&mut ctl, "click:20,400");
        assert_eq!((ctl.at, at(&ctl).as_str()), (0, "billing-agent"));

        // A third view does not fit this window.
        run(&mut ctl, "split");
        assert_eq!(ctl.views(), 2);
        assert!(ctl.ui.message.as_deref().unwrap().contains("too narrow"));
        // While a question is up, d is just a key that says no.
        run(&mut ctl, "toggle close split");
        assert_eq!(ctl.views(), 2);

        // z: this view alone.
        run(&mut ctl, "alone");
        assert_eq!((ctl.views(), ctl.at, ctl.ui.views), (1, 0, 1));
        assert!(ctl.ui.keys_here && ctl.ui.taken.is_empty());
    }

    #[test]
    fn a_change_of_order_in_one_view_leaves_the_other_on_its_terminal() {
        let mut ctl = work();
        // The left view in focus on billing-agent, the right one on the board.
        run(&mut ctl, "jump:2 split");
        assert_eq!(view_of(&ctl, 0), (Mode::Focus, "billing-agent".into()));
        let select = |ctl: &mut Control, name: &str| {
            let list = ctl.hub.list();
            let i = list.iter().position(|s| s.name == name).unwrap();
            ctl.ui.cursor = i;
            ctl.current = Some(list[i].id);
        };
        // A band moves up past billing's.
        select(&mut ctl, "spare");
        run(&mut ctl, "band:-1");
        assert_eq!(at(&ctl), "spare");
        assert_eq!(names(&ctl)[1], "spare", "{:?}", names(&ctl));
        assert_eq!(view_of(&ctl, 0), (Mode::Focus, "billing-agent".into()));
        // A terminal moves past the one the left view has open.
        select(&mut ctl, "billing-tests");
        run(&mut ctl, "move:-1");
        assert_eq!(at(&ctl), "billing-tests");
        assert_eq!(view_of(&ctl, 0), (Mode::Focus, "billing-agent".into()));
        // spare goes under invoices: from before billing to the end of the list.
        select(&mut ctl, "spare");
        run(&mut ctl, "parent type:invo open");
        assert_eq!(names(&ctl).last().map(String::as_str), Some("spare"));
        assert_eq!(at(&ctl), "spare");
        assert_eq!(view_of(&ctl, 0), (Mode::Focus, "billing-agent".into()));
    }

    #[test]
    fn inside_a_terminal_one_can_step_to_its_neighbours_and_to_other_worktrees() {
        let mut ctl = work();
        run(&mut ctl, "jump:2 sibling:1");
        assert_eq!(
            (ctl.ui.mode, at(&ctl).as_str()),
            (Mode::Focus, "billing-tests")
        );
        run(&mut ctl, "sibling:1");
        assert_eq!(
            at(&ctl),
            "invoices-agent",
            "along the lights, on into the next worktree"
        );
        run(&mut ctl, "sibling:1");
        assert_eq!(
            (ctl.ui.mode, at(&ctl).as_str()),
            (Mode::Focus, "shell"),
            "past a worktree without a terminal, round to the first"
        );
        run(&mut ctl, "sibling:-1");
        assert_eq!(at(&ctl), "invoices-agent");
        run(&mut ctl, "work:-1");
        assert_eq!(
            at(&ctl),
            "billing-agent",
            "into a worktree: to what presses most"
        );
        run(&mut ctl, "work:-1 work:-1");
        assert_eq!((ctl.ui.mode, at(&ctl).as_str()), (Mode::Overview, "spare"));
        // On the board every tile counts, a worktree without a terminal too.
        run(&mut ctl, "sibling:-1");
        assert_eq!(
            (ctl.ui.mode, at(&ctl).as_str()),
            (Mode::Overview, "invoices-agent")
        );
        run(&mut ctl, "sibling:1 sibling:1");
        assert_eq!(at(&ctl), "shell");
        // Side by side the step moves the keys from column to column, then on to the next
        // worktree, whose terminals take the columns.
        run(&mut ctl, "jump:2 beside sibling:1");
        assert_eq!(at(&ctl), "billing-tests");
        assert_eq!(ctl.ui.shown(&crate::board::items(&ctl.hub.list())).len(), 3);
        run(&mut ctl, "sibling:1");
        assert_eq!(at(&ctl), "invoices-agent");
        assert_eq!(ctl.ui.shown(&crate::board::items(&ctl.hub.list())).len(), 1);
        run(&mut ctl, "beside");
        // And back to where one was before.
        run(&mut ctl, "jump:1 jump:3 back");
        assert_eq!((ctl.ui.mode, at(&ctl).as_str()), (Mode::Focus, "shell"));
        run(&mut ctl, "back");
        assert_eq!(at(&ctl), "invoices-agent");
    }

    #[test]
    fn a_few_letters_find_a_terminal_by_worktree_branch_or_title() {
        let mut ctl = work();
        run(&mut ctl, "find type:bill");
        let tiles = crate::board::items(&ctl.hub.list());
        assert_eq!(crate::ui::find(&tiles, "bill").len(), 3);
        assert_eq!(crate::ui::find(&tiles, "feat/").len(), 1);
        assert_eq!(crate::ui::find(&tiles, "bill tests").len(), 1);
        // While the line is open every key is text, and the terminals stay as they are.
        run(&mut ctl, "type:x");
        assert_eq!(ctl.ui.input.as_ref().unwrap().text, "billx");
        run(&mut ctl, "erase down open");
        assert_eq!(
            (ctl.ui.mode, at(&ctl).as_str()),
            (Mode::Focus, "billing-agent")
        );
        assert!(ctl.ui.input.is_none());
        run(&mut ctl, "find type:nothing+like+it open");
        assert_eq!(at(&ctl), "billing-agent");
        run(&mut ctl, "find type:spare cancel");
        assert_eq!(at(&ctl), "billing-agent");
    }

    #[test]
    fn find_offers_worktrees_off_the_board_and_opening_one_brings_it_in() {
        let mut ctl = work();
        let dir = |name: &str| std::path::PathBuf::from(format!("/home/me/src/shop-wt/{name}"));
        ctl.hub.set_others(vec![
            (dir("spike-cache"), Some("spike/cache".into())),
            (dir("agent-a1f3"), None),
        ]);
        let before = ctl.hub.list().len();
        // Nothing typed: only the board, never a list of hundreds.
        let tiles = crate::board::items(&ctl.hub.list());
        let others = others(&ctl.hub);
        let on_board = crate::ui::find_all(&tiles, &others, "").len();
        assert_eq!(on_board, tiles.len());
        // Found by folder or branch.
        let found = crate::ui::find_all(&tiles, &others, "cache");
        assert_eq!(found, [crate::ui::Found::Other(0)]);
        run(&mut ctl, "find type:cache open");
        let list = ctl.hub.list();
        assert_eq!(list.len(), before + 1);
        assert_eq!(list[ctl.ui.cursor].name, "spike-cache");
        assert_eq!(ctl.ui.mode, Mode::Overview);
        assert_eq!(ctl.ui.others.len(), 1);
    }

    #[test]
    fn a_long_plan_names_every_file_and_scrolls_with_keys_and_the_wheel() {
        let mut text = String::from("worktree reports feat/reports\n");
        for i in 1..=12 {
            text.push_str(&format!("removal reports file logs/run-{i:02}.log\n"));
        }
        text.push_str("removal reports file web/.env\nremoval reports total 4096\n");
        let hub = Hub::new(Clock::fixed(), || {});
        let _player = Scenario::parse(&text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        run(&mut ctl, "remove");
        ctl.refresh();
        let lines: Vec<String> = ctl
            .ui
            .removal
            .clone()
            .unwrap()
            .lines
            .into_iter()
            .map(|(l, _)| l)
            .collect();
        // No name is left out for being one of many: .env is the thirteenth file.
        assert!(lines.contains(&"  web/.env".to_string()), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("not shown")), "{lines:?}");
        // As far down as there is more to show, and no further.
        run(&mut ctl, &"down ".repeat(40));
        let last = ctl.ui.removal_top;
        assert!(last > 0 && last < lines.len());
        run(&mut ctl, "down");
        assert_eq!(ctl.ui.removal_top, last);
        // The wheel, up three lines; Page Up to the top.
        ctl.wheel(0.0, 0.0, W, H, 3);
        assert_eq!(ctl.ui.removal_top, last - 3);
        ctl.apply(Cmd::Scroll(5), W, H);
        assert_eq!(ctl.ui.removal_top, 0);
        // The line is still open, and nothing was typed into it.
        assert_eq!(ctl.ui.input.as_ref().map(|i| i.text.as_str()), Some(""));
    }

    #[test]
    fn a_plan_put_in_place_after_the_word_is_shown_from_its_top() {
        use crate::git::tests::{real_repo, run_git};
        let (_, linked) = real_repo("ctl-remove-top");
        std::fs::write(linked.join(".gitignore"), ".env\ntarget/\n*.log\n").unwrap();
        run_git(&linked, &["commit", "-q", "-am", "logs"]);
        for i in 0..20 {
            std::fs::write(linked.join(format!("run-{i:02}.log")), "x").unwrap();
        }
        let hub = Hub::new(Clock::real(), || {});
        hub.add_dormant(&linked, None);
        let mut ctl = Control::new(hub, Mode::Overview);
        let wait = |ctl: &mut Control, what: &str, check: &dyn Fn(&Control) -> bool| {
            let start = std::time::Instant::now();
            loop {
                ctl.refresh();
                if check(ctl) {
                    return;
                }
                assert!(start.elapsed().as_secs() < 30, "timed out: {what}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        run(&mut ctl, "remove");
        wait(&mut ctl, "the plan", &|c| {
            c.ui.removal.as_ref().is_some_and(|v| v.ready)
        });
        run(&mut ctl, &"down ".repeat(40));
        assert!(ctl.ui.removal_top > 0, "the plan is long enough to scroll");
        // Something comes after the plan was shown; the word gives the new plan.
        std::fs::write(linked.join(".env"), "TOKEN=x\n").unwrap();
        run(&mut ctl, "type:remove open");
        let changed = |c: &Control| {
            c.ui.removal
                .as_ref()
                .is_some_and(|v| v.lines.iter().any(|(l, _)| l.contains("something changed")))
        };
        wait(&mut ctl, "the new plan", &changed);
        // From its top: the note is the first line seen.
        assert_eq!(ctl.ui.removal_top, 0);
        let first = &ctl.ui.removal.as_ref().unwrap().lines[0];
        assert!(
            first.0.contains("something changed") && first.1,
            "{first:?}"
        );
        assert!(linked.join(".env").exists());
    }

    #[test]
    fn shift_w_lists_worktrees_enter_opens_a_plan_and_the_list_comes_back_after_it() {
        use crate::board::{WorktreeRow, WorktreesView};
        let hub = Hub::new(Clock::real(), || {});
        hub.add_dormant(
            Path::new("/home/me/src/shop-wt/search"),
            Some("feat/search"),
        );
        let row = |name: &str, against: Option<&str>| WorktreeRow {
            path: format!("/home/me/src/shop-wt/{name}"),
            name: name.into(),
            branch: format!("feat/{name}"),
            under: "~/src/shop-wt".into(),
            idle: "30 d".into(),
            pr: String::new(),
            size: "1.0 GB".into(),
            against: against.map(String::from),
            read: true,
        };
        hub.stage_worktree_list(WorktreesView {
            rows: vec![
                row("search", None),
                row("old", None),
                row("busy", Some("active today")),
            ],
            head: "3 worktrees in 1 repository: 2 could go".into(),
            busy: None,
        });
        let mut ctl = Control::new(hub.clone(), Mode::Overview);
        run(&mut ctl, "worktrees");
        ctl.refresh();
        assert!(ctl.ui.input.as_ref().is_some_and(|i| i.worktrees));
        assert_eq!(ctl.ui.shown_worktrees().len(), 3);
        // The second row, whatever the board shows: it need not be on it.
        run(&mut ctl, "down open");
        ctl.refresh();
        assert!(ctl.ui.input.as_ref().is_some_and(|i| i.remove));
        assert!(hub.removal_open());
        assert_eq!(ctl.ui.removal.as_ref().unwrap().name, "old");
        // Escape keeps it, and the list is back, on the same row.
        run(&mut ctl, "cancel");
        ctl.refresh();
        assert!(!hub.removal_open());
        assert!(ctl.ui.input.as_ref().is_some_and(|i| i.worktrees));
        assert_eq!(
            ctl.ui.worktrees_pick.as_deref(),
            Some("/home/me/src/shop-wt/old")
        );
        // Escape again: closed, and nothing is read any more.
        run(&mut ctl, "cancel");
        ctl.refresh();
        assert!(ctl.ui.input.is_none());
        assert!(!hub.worktree_list_open());
        assert!(ctl.ui.worktrees.is_none());
    }
    #[test]
    fn shift_d_opens_a_plan_the_word_removes_and_escape_keeps_the_worktree() {
        use crate::git::tests::{real_repo, run_git};
        let (main, linked) = real_repo("ctl-remove");
        std::fs::write(linked.join(".env"), "TOKEN=x\n").unwrap();
        let hub = Hub::new(Clock::real(), || {});
        hub.add_dormant(&linked, None);
        let mut ctl = Control::new(hub, Mode::Overview);
        let wait = |ctl: &mut Control, what: &str, check: &dyn Fn(&Control) -> bool| {
            let start = std::time::Instant::now();
            loop {
                ctl.refresh();
                if check(ctl) {
                    return;
                }
                assert!(start.elapsed().as_secs() < 30, "timed out: {what}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        let ready = |c: &Control| c.ui.removal.as_ref().is_some_and(|v| v.ready);
        run(&mut ctl, "remove");
        assert!(ctl.ui.input.as_ref().is_some_and(|i| i.remove));
        wait(&mut ctl, "the plan", &ready);
        let plan = ctl.ui.removal.clone().unwrap();
        assert!(plan.lines.iter().any(|(l, _)| l == "  .env"), "{plan:?}");
        // Escape keeps it, and the plan closes with the line.
        run(&mut ctl, "cancel");
        assert!(ctl.ui.input.is_none() && ctl.ui.removal.is_none());
        assert!(!ctl.hub.removal_open());
        // A wrong word says so and removes nothing; the word does.
        run(&mut ctl, "remove");
        wait(&mut ctl, "the plan again", &ready);
        run(&mut ctl, "type:keep open");
        assert!(ctl
            .ui
            .message
            .as_deref()
            .unwrap()
            .contains("nothing was removed"));
        assert!(linked.exists() && ctl.ui.input.is_some());
        run(&mut ctl, "type:remove open");
        wait(&mut ctl, "it is removed", &|c| c.ui.input.is_none());
        let said = ctl.ui.message.clone().unwrap();
        assert!(said.contains("its branch feat/fix stays"), "{said}");
        assert!(!linked.exists());
        assert!(run_git(&main, &["branch", "--list", "feat/fix"]).contains("feat/fix"));
    }
    #[test]
    fn shift_tab_in_the_new_worktree_line_picks_where_it_comes_off_from_once() {
        use crate::board::Base;
        let mut ctl = work();
        run(&mut ctl, "new-work type:fix/x");
        let base = |ctl: &Control| ctl.ui.input.as_ref().unwrap().base;
        assert_eq!(base(&ctl), Base::Here, "the selected worktree first");
        run(&mut ctl, "base");
        assert_eq!(base(&ctl), Base::Main);
        run(&mut ctl, "base");
        assert_eq!(base(&ctl), Base::Origin);
        run(&mut ctl, "base");
        assert_eq!(base(&ctl), Base::Here, "round again");
        // Typing and the model are left alone.
        run(&mut ctl, "base down");
        assert_eq!(ctl.ui.input.as_ref().unwrap().text, "fix/x");
        assert_eq!(base(&ctl), Base::Main);
        // Each line starts at the default again.
        run(&mut ctl, "cancel new-work");
        assert_eq!(base(&ctl), Base::Here);
        // The agent line has no base.
        run(&mut ctl, "cancel agent base");
        assert_eq!(base(&ctl), Base::Here);
    }

    #[test]
    fn tab_in_the_new_worktree_line_picks_the_model_and_it_is_kept() {
        let mut ctl = work();
        run(&mut ctl, "new-work type:feat/x+do+it");
        let model = |ctl: &Control| ctl.ui.input.as_ref().unwrap().model_name();
        assert_eq!(model(&ctl), None, "Claude Code's own default first");
        run(&mut ctl, "down");
        assert_eq!(model(&ctl), Some("opus"));
        run(&mut ctl, "down down");
        assert_eq!(model(&ctl), Some("haiku"));
        run(&mut ctl, "down");
        assert_eq!(model(&ctl), Some("fable"));
        run(&mut ctl, "down");
        assert_eq!(model(&ctl), None, "round again");
        run(&mut ctl, "up up");
        assert_eq!(model(&ctl), Some("haiku"));
        // Typing goes on as text; the choice stays.
        run(&mut ctl, "type:+now");
        assert_eq!(ctl.ui.input.as_ref().unwrap().text, "feat/x do it now");
        assert_eq!(model(&ctl), Some("haiku"));
        // Esc forgets it; Enter hands it over and offers it first next time.
        run(&mut ctl, "cancel new-work");
        assert_eq!(model(&ctl), None);
        run(&mut ctl, "down down type:x open");
        assert_eq!(
            ctl.ui.submitted_model, None,
            "taken by the worktree it made"
        );
        run(&mut ctl, "new-work");
        assert_eq!(model(&ctl), Some("sonnet"));
    }

    #[test]
    fn a_asks_for_the_model_and_a_first_prompt_beside_a_terminal_and_on_a_bare_tile() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("ctl-agent-model");
        let _ = std::fs::remove_dir_all(&root);
        let (here, bare) = (root.join("shop"), root.join("spare"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(&bare).unwrap();
        let hub = Hub::with_hooks(Clock::real(), || {});
        // A stand-in for Claude Code that stays, to see how it was called.
        hub.set_agent_program(Some(crate::hub::tests::lasting_agent()));
        hub.spawn(&[], Some(&here)).unwrap();
        hub.add_dormant(&bare, None);
        let mut ctl = Control::new(hub, Mode::Overview);
        ctl.sync();
        let started = |ctl: &Control| ctl.hub.list().iter().map(|s| s.id).max().unwrap();
        let before = started(&ctl);
        let command = |ctl: &Control| {
            let id = started(ctl);
            let list = ctl.hub.list();
            list.iter().find(|s| s.id == id).unwrap().command.join(" ")
        };

        // Beside a terminal: the line first, nothing started yet.
        run(&mut ctl, "agent");
        let input = ctl.ui.input.as_ref().unwrap();
        assert!(input.agent && input.at.is_none());
        assert_eq!(started(&ctl), before);
        run(&mut ctl, "down down type:fix+the+test open");
        assert!(
            started(&ctl) > before,
            "Enter starts it: {:?}",
            ctl.ui.message
        );
        let made = command(&ctl);
        assert!(made.contains("--model sonnet"), "{made}");
        assert!(made.ends_with("fix the test"), "{made}");

        // On a worktree without a terminal: the last model is offered first; no prompt
        // is fine.
        assert_eq!(ctl.ui.mode, Mode::Focus, "it shows the new agent");
        ctl.ui.mode = Mode::Overview;
        ctl.ui.cursor = ctl.hub.list().iter().position(|s| s.dormant).unwrap();
        ctl.sync();
        run(&mut ctl, "agent");
        let input = ctl.ui.input.as_ref().unwrap();
        assert_eq!(input.model_name(), Some("sonnet"));
        assert!(input.at.is_some());
        run(&mut ctl, "open");
        let made = command(&ctl);
        assert!(made.ends_with("--model sonnet"), "{made}");
        assert!(
            ctl.hub.list().iter().all(|s| !s.dormant),
            "the tile has its agent"
        );

        // Esc starts nothing.
        let now = started(&ctl);
        ctl.ui.mode = Mode::Overview;
        run(&mut ctl, "agent cancel");
        assert_eq!(started(&ctl), now);
        for s in ctl.hub.list() {
            s.kill();
        }
        ctl.hub.cleanup();
    }

    #[test]
    fn ctrl_shift_o_opens_the_selected_terminal_or_says_why_not() {
        let (mut ctl, _player) = five();
        // No browser view: nothing opens, and the user reads why.
        assert_eq!(ctl.browser_link(None), None);
        assert!(ctl.ui.message.as_deref().unwrap().contains("--no-web"));
        // The next key takes the message away.
        ctl.key_pressed();
        assert_eq!(ctl.ui.message, None);

        let web = crate::server::start(ctl.hub.clone(), 0).unwrap();
        let id = ctl.selected().unwrap().id;
        let link = ctl.browser_link(Some(&web));
        let said = ctl.ui.message.clone().unwrap();
        match web.built() {
            true => {
                assert_eq!(link, Some(web.link(id)));
                assert_eq!(said, "opened \"a\" in your browser");
            }
            false => {
                assert_eq!(link, None);
                assert!(said.contains("cargo xtask web"), "{said}");
            }
        }
    }

    #[test]
    fn a_line_open_at_a_restart_comes_back_with_what_was_typed() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("ctl-line");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("line.json");
        let mut ctl = work();
        let tile = ctl
            .hub
            .list()
            .iter()
            .position(|s| s.name == "billing-tests")
            .unwrap();
        let id = ctl.hub.list()[tile].id;
        ctl.focus(id);
        ctl.set_mode(Mode::Overview);
        run(&mut ctl, "agent type:split+the+invoices down");
        ctl.save_line(&file);

        // The next remora, on the same board.
        let mut next = work();
        next.restore_line(&file);
        let input = next.ui.input.as_ref().expect("the line is open again");
        assert!(input.agent && !input.find);
        assert_eq!(input.text, "split the invoices");
        assert_eq!(input.model, 1, "the model picked");
        assert_eq!(
            next.hub.list()[next.ui.cursor].group().key,
            ctl.hub.list()[tile].group().key
        );
        assert!(!file.exists(), "once");
        // Typing goes on where it was.
        run(&mut next, "type:+now");
        assert_eq!(
            next.ui.input.as_ref().unwrap().text,
            "split the invoices now"
        );
        assert_eq!(
            next.hub.list()[next.ui.cursor].group().key,
            ctl.hub.list()[tile].group().key
        );
        // A line open holds a restart when idle up.
        next.hub.request_restart(true);
        assert!(!next.hub.restart_due());

        // No line open: nothing saved, nothing opens.
        run(&mut ctl, "cancel");
        ctl.save_line(&file);
        assert!(!file.exists());
        let mut again = work();
        again.restore_line(&file);
        assert!(again.ui.input.is_none());
    }

    #[test]
    fn terminals_follow_the_window_once_it_stands_still() {
        // Why: a screen made smaller and larger again has lost the lines below the cursor.
        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        let mut term = vt100::Parser::new(size(10), size(20), 0);
        term.process(b"\x1b[?1049h\x1b[10;1Hstatus\x1b[6;1H");
        term.screen_mut().set_size(size(7), size(20));
        term.screen_mut().set_size(size(10), size(20));
        assert!(!term.screen().contents().contains("status"));

        let mut ctl = Control::new(Hub::new(Clock::fixed(), || {}), Mode::Overview);
        assert_eq!(ctl.fit_in(0), None);
        ctl.window_resized(1000);
        assert_eq!(ctl.fit_in(1100), Some(50));
        // Changed again before that: the wait starts over.
        ctl.window_resized(1100);
        assert_eq!(ctl.fit_in(1150), Some(100));
        assert_eq!(ctl.fit_in(1300), Some(0));
        ctl.fitted();
        assert_eq!(ctl.fit_in(1300), None);
    }

    #[test]
    fn side_by_side_gives_each_terminal_its_columns_grid_and_back() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("ctl-beside");
        let _ = std::fs::remove_dir_all(&root);
        let (shop, docs) = (root.join("shop"), root.join("docs"));
        std::fs::create_dir_all(&shop).unwrap();
        std::fs::create_dir_all(&docs).unwrap();
        let hub = Hub::new(Clock::real(), || {});
        let builder = hub.spawn(&[], Some(&shop)).unwrap();
        let watcher = hub.spawn(&[], Some(&shop)).unwrap();
        let other = hub.spawn(&[], Some(&docs)).unwrap();
        let mut ctl = Control::new(hub, Mode::Overview);
        ctl.sync();
        // A stand-in for the window's font: ten pixels a column, twenty a row.
        let (w, h) = (1200.0, 800.0);
        let grids = |ui: &Ui, w: f32, items: &[crate::board::Item]| {
            let full = ((w / 10.0) as u16, (h / 20.0) as u16);
            let mut each = vec![full; items.len()];
            let shown = ui.shown(items);
            if shown.len() > 1 {
                for (k, c) in ui.columns(w, h, shown.len()).iter().enumerate() {
                    each[shown[k]] = ((c.w / 10.0) as u16, (c.h / 20.0) as u16);
                }
            }
            (each, full)
        };
        ctl.ui.cursor = ctl
            .hub
            .list()
            .iter()
            .position(|s| s.id == builder.id)
            .unwrap();
        ctl.apply(Cmd::Open, w, h);
        ctl.apply(Cmd::Beside, w, h);
        ctl.fit(w, grids);
        assert_eq!(builder.grid(), (59, 40), "half the width, less the gap");
        assert_eq!(watcher.grid(), (59, 40));
        assert_eq!(
            other.grid(),
            (120, 40),
            "another worktree keeps the whole window"
        );

        // A split window: each view's terminals get that view's width. The new view is on
        // the board, and the docs terminal opened there gets half the window.
        ctl.apply(Cmd::Split, w, h);
        assert!(ctl.focus(other.id));
        assert_eq!((ctl.at, ctl.view(0).mode), (1, Mode::Focus));
        ctl.fit(w, grids);
        assert_eq!(other.grid(), (59, 40), "half the window, less the gap");
        assert_eq!(builder.grid(), (29, 40), "a column of the left half");
        assert_eq!(watcher.grid(), (29, 40));
        // One view again: the left one's columns get the whole window back.
        ctl.apply(Cmd::Across, w, h);
        ctl.apply(Cmd::Alone, w, h);
        ctl.fit(w, grids);
        assert_eq!(builder.grid(), (59, 40));
        assert_eq!(other.grid(), (120, 40));

        // Off again: everyone has the whole window.
        ctl.apply(Cmd::Beside, w, h);
        ctl.fit(w, grids);
        assert_eq!(builder.grid(), (120, 40));
        assert_eq!(watcher.grid(), (120, 40));
        for s in ctl.hub.list() {
            s.kill();
        }
        ctl.hub.cleanup();
    }

    #[test]
    fn shift_l_starts_an_agent_from_a_pasted_link_by_the_launcher_picked() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("ctl-launch");
        let _ = std::fs::remove_dir_all(&root);
        let here = root.join("shop");
        std::fs::create_dir_all(&here).unwrap();
        let hub = Hub::with_hooks(Clock::real(), || {});
        // A stand-in for Claude Code that stays, to see how it was called.
        hub.set_agent_program(Some(crate::hub::tests::lasting_agent()));
        hub.spawn(&[], Some(&here)).unwrap();
        hub.set_launchers(crate::board::Launcher::parse_all(&serde_json::json!([
            {"label": "Help", "match": "https://chat.example.com/t/", "prompt": "/thread-helper {url}"},
            {"label": "Analyze", "match": "https://chat.example.com/t/", "prompt": "/analyze {url} {text}", "model": "haiku"},
        ])));
        // The repository's own launchers come with it, marked with its worktree.
        std::fs::create_dir_all(here.join(".remora")).unwrap();
        std::fs::write(
            here.join(".remora/launchers.json"),
            r#"[{"label": "Review", "match": "https://chat.example.com/t/", "prompt": "/review {url}"}]"#,
        )
        .unwrap();
        let all = hub.launchers();
        let labels: Vec<_> = all.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(labels, ["Help", "Analyze", "Review"]);
        assert_eq!(all[2].repo, Some(crate::hub::group_key(&here)));
        let mut ctl = Control::new(hub, Mode::Overview);
        ctl.sync();
        let newest = |ctl: &Control| ctl.hub.list().iter().map(|s| s.id).max().unwrap();
        let before = newest(&ctl);

        run(&mut ctl, "launch");
        assert!(ctl.ui.input.as_ref().unwrap().launch);
        assert!(ctl.ui.paste("https://example.org/nope\n"));
        run(&mut ctl, "open");
        assert_eq!(newest(&ctl), before, "no launcher takes it: nothing starts");
        assert!(ctl.ui.input.is_some(), "the line stays, to fix the link");

        run(&mut ctl, "cancel launch");
        ctl.ui.paste("https://chat.example.com/t/C1/p2");
        run(&mut ctl, "type:+why+red down open");
        assert!(
            newest(&ctl) > before,
            "Enter starts it: {:?}",
            ctl.ui.message
        );
        let list = ctl.hub.list();
        let made = list
            .iter()
            .find(|s| s.id == newest(&ctl))
            .unwrap()
            .command
            .join(" ");
        assert!(made.contains("--model haiku"), "{made}");
        assert!(
            made.ends_with("/analyze https://chat.example.com/t/C1/p2 why red"),
            "{made}"
        );
        assert_eq!(ctl.ui.mode, Mode::Focus, "it shows the new agent");
        for s in ctl.hub.list() {
            s.kill();
        }
        ctl.hub.cleanup();
    }

    #[test]
    fn a_click_with_ctrl_on_a_link_hands_it_to_the_window_and_only_in_focus() {
        let text = "session docs\n@0 build done: https://ci.example/runs/42\\r\\n\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 100);
        ctl.sync();
        run(&mut ctl, "link:0,20");
        assert_eq!(ctl.link, None, "the overview has no terminal to click into");
        run(&mut ctl, "open link:0,20");
        assert_eq!(ctl.link.as_deref(), Some("https://ci.example/runs/42"));
        ctl.link = None;
        run(&mut ctl, "link:0,2");
        assert_eq!(ctl.link, None, "no link there");
    }

    #[test]
    fn t_opens_the_review_thread_of_the_selected_pull_request() {
        let text = "session docs\n%0 {\"number\":12,\"state\":\"open\",\"thread\":\"https://chat.example.com/t/9\"}\nsession auth\n%0 {\"number\":13,\"state\":\"open\"}\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 100);
        ctl.sync();
        // The cursor follows the session it is on, so pick by session.
        let pick = |ctl: &mut Control, name: &str| {
            let list = ctl.hub.list();
            let i = list.iter().position(|s| s.title() == name).unwrap();
            ctl.ui.cursor = i;
            ctl.current = Some(list[i].id);
        };
        pick(&mut ctl, "docs");
        run(&mut ctl, "thread");
        assert_eq!(ctl.link.as_deref(), Some("https://chat.example.com/t/9"));
        ctl.link = None;
        pick(&mut ctl, "auth");
        run(&mut ctl, "thread");
        assert_eq!(ctl.link, None, "no thread line in its body");
        assert_eq!(ctl.ui.message.as_deref(), Some(crate::board::NO_THREAD));
    }

    #[test]
    fn r_opens_the_selected_pull_request() {
        let text = "session docs\n%0 {\"number\":12,\"state\":\"open\",\"url\":\"https://code.example.com/acme/docs/pull/12\"}\nsession auth\n%0 {\"number\":13,\"state\":\"open\"}\n";
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = Scenario::parse(text).unwrap().start(&hub);
        let mut ctl = Control::new(hub, Mode::Overview);
        player.advance(&ctl.hub, 100);
        ctl.sync();
        // The cursor follows the session it is on, so pick by session.
        let pick = |ctl: &mut Control, name: &str| {
            let list = ctl.hub.list();
            let i = list.iter().position(|s| s.title() == name).unwrap();
            ctl.ui.cursor = i;
            ctl.current = Some(list[i].id);
        };
        pick(&mut ctl, "docs");
        run(&mut ctl, "pr");
        assert_eq!(
            ctl.link.as_deref(),
            Some("https://code.example.com/acme/docs/pull/12")
        );
        ctl.link = None;
        pick(&mut ctl, "auth");
        run(&mut ctl, "pr");
        assert_eq!(ctl.link, None, "no link from gh");
        assert_eq!(ctl.ui.message.as_deref(), Some(crate::board::NO_PR));
    }

    #[test]
    fn p_picks_what_a_worktree_stands_under_and_never_a_loop() {
        let mut ctl = work();
        let depth = |ctl: &Control, name: &str| {
            let list = ctl.hub.list();
            list.iter().find(|s| s.name == name).unwrap().group().depth
        };
        let select = |ctl: &mut Control, name: &str| {
            ctl.ui.cursor = ctl.hub.list().iter().position(|s| s.name == name).unwrap();
            ctl.sync();
        };
        let picked = |ctl: &Control| -> Vec<String> {
            let items = crate::board::items(&ctl.hub.list());
            let text = &ctl.ui.input.as_ref().unwrap().text;
            crate::ui::parent_picks(&items, ctl.ui.cursor, text)
                .into_iter()
                .map(|p| match p {
                    crate::ui::Pick::Automatic => "Automatic".to_string(),
                    crate::ui::Pick::NoParent => "No parent".to_string(),
                    crate::ui::Pick::Group(i) => items[i].group.name.clone(),
                })
                .collect()
        };
        assert_eq!(depth(&ctl, "invoices-agent"), 1);

        // Everything but itself, in board order, after the two choices.
        select(&mut ctl, "invoices-agent");
        run(&mut ctl, "parent");
        assert_eq!(
            picked(&ctl),
            ["Automatic", "No parent", "shop", "billing", "spare"]
        );
        run(&mut ctl, "type:no open");
        assert_eq!(
            depth(&ctl, "invoices-agent"),
            0,
            "No parent beats what remora knows"
        );
        assert!(ctl.ui.input.is_none());

        // Billing under invoices; then invoices cannot go under billing.
        select(&mut ctl, "billing-agent");
        run(&mut ctl, "parent type:invo open");
        assert_eq!(depth(&ctl, "billing-agent"), 1);
        select(&mut ctl, "invoices-agent");
        run(&mut ctl, "parent");
        assert!(
            !picked(&ctl).contains(&"billing".to_string()),
            "{:?}",
            picked(&ctl)
        );
        run(&mut ctl, "cancel");

        // Automatic gives the rules back.
        select(&mut ctl, "billing-agent");
        run(&mut ctl, "parent type:auto open");
        select(&mut ctl, "invoices-agent");
        run(&mut ctl, "parent type:auto open");
        assert_eq!(depth(&ctl, "billing-agent"), 0);
        assert_eq!(depth(&ctl, "invoices-agent"), 1);
    }

    #[test]
    fn the_same_number_again_walks_the_terminals_of_that_worktree() {
        let mut ctl = work();
        run(&mut ctl, "jump:2");
        assert_eq!(at(&ctl), "billing-agent", "first to what presses most");
        run(&mut ctl, "jump:2");
        assert_eq!(at(&ctl), "billing-tests");
        run(&mut ctl, "jump:2");
        assert_eq!(at(&ctl), "billing-shell");
        // From the overview a number always opens what presses most.
        run(&mut ctl, "toggle jump:2");
        assert_eq!(
            (ctl.ui.mode, at(&ctl).as_str()),
            (Mode::Focus, "billing-agent")
        );
    }
}
